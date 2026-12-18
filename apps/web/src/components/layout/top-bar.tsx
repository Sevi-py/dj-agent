import { AlertTriangle, AudioLines, Check, CircleHelp, Cpu, Loader2, Magnet, PanelRight, Speaker } from 'lucide-react'
import { useEffect, useState } from 'react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { LevelMeter } from '@/components/ui/level-meter'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip } from '@/components/ui/tooltip'
import { sendCommand } from '@/lib/commands'
import { API_BASE, MOCK_MODE } from '@/lib/config'
import { connection } from '@/lib/connection'
import { useJobs, useStemBackend, useTracks } from '@/lib/queries'
import { engineStore, getDeck, useEngine } from '@/lib/store'
import { useUi } from '@/lib/ui-store'
import { cn } from '@/lib/utils'

const readMaster = () => engineStore.getState().state?.master_level ?? null

export function TopBar() {
  const toggleAgent = useUi((s) => s.toggleAgentPanel)
  const agentOpen = useUi((s) => s.agentPanelOpen)
  const setShortcuts = useUi((s) => s.setShortcutsOpen)
  return (
    <header className="flex h-12 shrink-0 items-center gap-3 border-b border-line bg-panel/80 px-3 backdrop-blur">
      <div className="flex items-center gap-2">
        <div className="relative flex size-7 items-center justify-center rounded-lg bg-gradient-to-br from-deck-a via-[#7c6cff] to-deck-b shadow-[0_0_20px_-4px_#7c6cff]">
          <AudioLines className="size-4 text-white" />
        </div>
        <div className="leading-tight">
          <div className="text-sm font-bold tracking-tight text-fg">DJ Agent</div>
          <div className="text-[9px] font-semibold tracking-[0.18em] text-faint">PERFORMANCE DECK</div>
        </div>
      </div>
      <div className="mx-1 h-6 w-px bg-line-2" />
      <ConnectionStatus />
      <AudioStatus />
      <div className="mx-1 h-6 w-px bg-line-2" />
      <MasterSection />
      <div className="ml-auto flex items-center gap-2">
        <QuantizeToggle />
        <JobsIndicator />
        <Tooltip content="Keyboard shortcuts (?)">
          <Button variant="ghost" size="icon-sm" onClick={() => setShortcuts(true)} aria-label="Keyboard shortcuts">
            <CircleHelp className="size-4" />
          </Button>
        </Tooltip>
        <Tooltip content={agentOpen ? 'Hide agent panel' : 'Show agent panel'}>
          <Button variant="ghost" size="icon-sm" onClick={toggleAgent} aria-label="Toggle agent panel" className={cn(agentOpen && 'text-fg')}>
            <PanelRight className="size-4" />
          </Button>
        </Tooltip>
      </div>
    </header>
  )
}

function ConnectionStatus() {
  const status = useEngine((s) => s.connection)
  const reconnectAt = useEngine((s) => s.reconnectAt)
  const [, force] = useState(0)
  useEffect(() => {
    if (status !== 'closed') return
    const t = window.setInterval(() => force((n) => n + 1), 500)
    return () => window.clearInterval(t)
  }, [status])
  const target = API_BASE || window.location.host
  const secs = reconnectAt ? Math.max(0, Math.ceil((reconnectAt - Date.now()) / 1000)) : 0
  const meta = {
    open: { dot: 'bg-ok shadow-[0_0_8px_var(--color-ok)]', text: 'Connected', cls: 'text-ok' },
    mock: { dot: 'bg-master shadow-[0_0_8px_var(--color-master)]', text: 'Mock engine', cls: 'text-master' },
    connecting: { dot: 'bg-warn animate-pulse', text: 'Connecting…', cls: 'text-warn' },
    closed: { dot: 'bg-danger', text: `Offline · retry ${secs}s`, cls: 'text-danger' },
  }[status]
  return (
    <Tooltip content={MOCK_MODE ? 'Running against the in-browser mock engine (?mock=1)' : `Engine WebSocket at ${target}/api/ws`}>
      <button
        type="button"
        onClick={() => connection.retryNow()}
        className={cn('flex items-center gap-1.5 rounded-md border border-line-2 bg-black/30 px-2 py-1 text-[11px] font-semibold', meta.cls)}
      >
        <span className={cn('size-1.5 rounded-full', meta.dot)} />
        {meta.text}
      </button>
    </Tooltip>
  )
}

function AudioStatus() {
  const ok = useEngine((s) => s.state?.audio_ok ?? null)
  const device = useEngine((s) => s.state?.audio_device ?? null)
  if (ok === null) return null
  return (
    <Tooltip content={ok ? `Audio output: ${device ?? 'default device'}` : 'Audio output unavailable'}>
      <div className={cn('flex max-w-56 items-center gap-1.5 text-[11px]', ok ? 'text-muted' : 'text-danger')}>
        {ok ? <Speaker className="size-3.5 shrink-0" /> : <AlertTriangle className="size-3.5 shrink-0" />}
        <span className="truncate">{ok ? (device ?? 'Audio OK') : 'No audio device'}</span>
      </div>
    </Tooltip>
  )
}

function MasterSection() {
  const masterDeck = useEngine((s) => s.state?.master_deck ?? null)
  const bpm = useEngine((s) => {
    const d = s.state?.master_deck ? getDeck(s.state, s.state.master_deck) : null
    return d?.track ? d.bpm : null
  })
  return (
    <div className="flex items-center gap-3">
      <div className="flex flex-col gap-0.5">
        <span className="label leading-none">Master</span>
        <LevelMeter read={readMaster} orientation="horizontal" className="h-[11px] w-40" gap={1} />
      </div>
      <div className="flex items-center gap-2 rounded-md border border-line-2 bg-black/30 px-2 py-0.5">
        <span
          data-deck={masterDeck ?? undefined}
          className={cn(
            'flex size-5 items-center justify-center rounded text-[10px] font-black',
            masterDeck ? 'bg-deck text-black' : 'bg-raised text-faint',
          )}
        >
          {masterDeck ? masterDeck.toUpperCase() : '–'}
        </span>
        <div className="leading-none">
          <div className="font-mono text-[15px] font-bold text-fg tabular">{bpm !== null ? bpm.toFixed(2) : '---.--'}</div>
          <div className="text-[8px] font-semibold tracking-[0.15em] text-faint">MASTER BPM</div>
        </div>
      </div>
    </div>
  )
}

function QuantizeToggle() {
  const q = useEngine((s) => s.state?.quantize ?? false)
  return (
    <Tooltip content="Quantize: snap cues, loops and jumps to the beatgrid">
      <Button
        size="sm"
        variant="outline"
        className={cn(q && 'border-warn/60 bg-warn/10 text-warn hover:text-warn')}
        onClick={() => void sendCommand({ type: 'set_quantize', enabled: !q })}
      >
        <Magnet className="size-3.5" /> Quantize
      </Button>
    </Tooltip>
  )
}

function JobsIndicator() {
  const { data: jobs } = useJobs()
  const { data: tracks } = useTracks()
  const backend = useStemBackend()
  const active = (jobs ?? []).filter((j) => j.status === 'queued' || j.status === 'running')
  const failed = (jobs ?? []).filter((j) => j.status === 'failed')
  const sorted = [...(jobs ?? [])].sort((a, b) => b.id - a.id).slice(0, 12)
  const title = (id: string) => tracks?.find((t) => t.id === id)?.title ?? id
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button size="sm" variant="outline" className={cn(active.length > 0 && 'border-deck-a/50 text-deck-a')}>
          {active.length > 0 ? <Loader2 className="size-3.5 animate-spin" /> : <AudioLines className="size-3.5" />}
          Stems
          {active.length > 0 && <span className="rounded bg-deck-a/20 px-1 font-mono text-[10px]">{active.length}</span>}
          {failed.length > 0 && active.length === 0 && <span className="size-1.5 rounded-full bg-danger" />}
        </Button>
      </PopoverTrigger>
      <PopoverContent className="w-96 p-0">
        <div className="flex items-center justify-between border-b border-line px-3 py-2">
          <span className="text-xs font-semibold">Stem separation jobs</span>
          {backend.data && (
            <span className="flex items-center gap-1 text-[10px] text-muted">
              <Cpu className="size-3" /> {backend.data.gpu}
            </span>
          )}
        </div>
        {backend.data && (
          <div className="flex flex-wrap gap-1 border-b border-line px-3 py-1.5 text-[10px] text-faint">
            <Badge variant={backend.data.colab_installed ? 'ok' : 'warn'}>
              {backend.data.colab_installed ? `Colab ${backend.data.colab_version ?? ''}` : 'Colab not installed'}
            </Badge>
            <Badge>{backend.data.session ? `session ${backend.data.session}` : 'no session'}</Badge>
            <Badge>vocals: {backend.data.vocal_model}</Badge>
            <Badge>drums: {backend.data.drum_model}</Badge>
          </div>
        )}
        <div className="scrollbar-thin max-h-80 overflow-auto p-1.5">
          {sorted.length === 0 && <div className="px-2 py-6 text-center text-xs text-faint">No jobs yet. Use “Separate stems” on a track.</div>}
          {sorted.map((j) => (
            <div key={j.id} className="rounded-md px-2 py-1.5 hover:bg-raised">
              <div className="flex items-center justify-between gap-2 text-xs">
                <span className="truncate font-medium text-fg">{title(j.track_id)}</span>
                <span
                  className={cn(
                    'flex shrink-0 items-center gap-1 text-[10px] font-semibold uppercase',
                    j.status === 'done' && 'text-ok',
                    j.status === 'failed' && 'text-danger',
                    (j.status === 'running' || j.status === 'queued') && 'text-deck-a',
                  )}
                >
                  {j.status === 'done' && <Check className="size-3" />}
                  {j.status === 'failed' && <AlertTriangle className="size-3" />}
                  {j.status === 'running' && <Loader2 className="size-3 animate-spin" />}
                  {j.status}
                </span>
              </div>
              <div className="mt-1 flex items-center gap-2">
                <div className="h-1 flex-1 overflow-hidden rounded-full bg-black">
                  <div
                    className={cn('h-full rounded-full', j.status === 'failed' ? 'bg-danger' : j.status === 'done' ? 'bg-ok' : 'progress-stripes bg-deck-a')}
                    style={{ width: `${Math.max(2, j.progress * 100)}%` }}
                  />
                </div>
                <span className="w-8 text-right font-mono text-[10px] text-muted tabular">{Math.round(j.progress * 100)}%</span>
              </div>
              <div className="mt-0.5 truncate text-[10px] text-faint">{j.error ?? j.stage}</div>
            </div>
          ))}
        </div>
      </PopoverContent>
    </Popover>
  )
}
