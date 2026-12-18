import { Bot, ChevronRight, Keyboard, MousePointer2, Server, Sparkles, Trash2, X } from 'lucide-react'
import { useEffect, useRef, type KeyboardEvent } from 'react'
import { sendCommand } from '@/lib/commands'
import { Button } from '@/components/ui/button'
import { clearActivity, useEngine, type ActivityEntry, type ActivitySource } from '@/lib/store'
import { useUi, type AgentView } from '@/lib/ui-store'
import { cn } from '@/lib/utils'
import { AgentChat } from './agent-chat'

const SOURCE_ICON: Record<ActivitySource, typeof Bot> = {
  ui: MousePointer2,
  keyboard: Keyboard,
  agent: Bot,
  engine: Server,
}

const VIEWS: { id: AgentView; label: string }[] = [
  { id: 'chat', label: 'Chat' },
  { id: 'mix', label: 'Mix & activity' },
]

export function AgentPanel() {
  const open = useUi((s) => s.agentPanelOpen)
  const toggle = useUi((s) => s.toggleAgentPanel)
  const view = useUi((s) => s.agentView)
  if (!open) return null
  return (
    <aside
      aria-label="AI DJ"
      className="flex min-h-0 w-[320px] shrink-0 flex-col border-l border-line bg-panel/60 max-md:absolute max-md:inset-0 max-md:z-30 max-md:w-full max-md:border-l-0 max-md:bg-panel min-[1440px]:w-[360px] 2xl:w-[400px]"
    >
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-line pr-2 pl-3">
        <Sparkles className="size-3.5 text-master" />
        <ViewTabs />
        <Button variant="ghost" size="icon-sm" className="ml-auto max-md:size-9" onClick={toggle} aria-label="Close AI DJ panel">
          <ChevronRight className="size-4 max-md:hidden" />
          <X className="size-4 md:hidden" />
        </Button>
      </div>
      <div role="tabpanel" id="agent-view" aria-labelledby={`agent-tab-${view}`} className="flex min-h-0 flex-1 flex-col">
        {view === 'chat' ? (
          <AgentChat />
        ) : (
          <>
            <MixControls />
            <ActivityLog className="min-h-0 flex-1" />
          </>
        )}
      </div>
    </aside>
  )
}

function ViewTabs() {
  const view = useUi((s) => s.agentView)
  const setView = useUi((s) => s.setAgentView)
  const mixing = useEngine((s) => !!s.state?.mix)
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const i = VIEWS.findIndex((v) => v.id === view)
    const next = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: VIEWS.length - 1 }[e.key]
    if (next === undefined) return
    // Arrow keys nudge the decks everywhere else.
    e.preventDefault()
    e.stopPropagation()
    const target = VIEWS[(next + VIEWS.length) % VIEWS.length].id
    setView(target)
    document.getElementById(`agent-tab-${target}`)?.focus()
  }
  return (
    <div role="tablist" aria-label="AI DJ views" onKeyDown={onKeyDown} className="flex h-full gap-1">
      {VIEWS.map((v) => (
        <button
          key={v.id}
          type="button"
          role="tab"
          id={`agent-tab-${v.id}`}
          aria-selected={view === v.id}
          aria-controls="agent-view"
          tabIndex={view === v.id ? 0 : -1}
          onClick={() => setView(v.id)}
          className={cn(
            'flex items-center gap-1.5 border-b-2 border-transparent px-2 pt-0.5 text-xs font-semibold text-muted hover:text-fg focus-visible:-outline-offset-2',
            view === v.id && 'border-master text-fg',
          )}
        >
          {v.label}
          {v.id === 'mix' && mixing && <span className="size-1.5 rounded-full bg-master" title="Mix in progress" />}
        </button>
      ))}
    </div>
  )
}

const styles = {
  beat_trade: ['Beat trade', 'Tease the new groove, trade two-beat phrases, then cut back and forth on the beat.'],
  bass_swap: ['Bass swap', 'Layer the rhythms, then swap basslines at the midpoint.'],
  vocal_relay: ['Vocal relay', 'Keep the first vocal over the new groove, then hand off the lead.'],
  tempo_blend: ['Tempo blend', 'Layer the new instrumental over the outgoing beat and shift both songs to the new tempo.'],
  tempo_bridge: ['Tempo bridge', 'Shift the beat over two bars, then let the echo ring into the next song.'],
  echo_drop: ['Echo drop', 'Sweep the lows away and echo into a quick cut.'],
  filter_sweep: ['Filter sweep', 'Open up the new track as the old one thins out.'],
}

function MixControls() {
  const state = useEngine((s) => s.state)
  const live = useEngine((s) => s.connection === 'open')
  const mix = state?.mix
  const decks = state?.decks ?? []
  const next = decks.find((d) => !d.playing)
  const hint = !live || !state ? 'Connect to live playback to mix.'
    : decks.some((d) => !d.track || d.loading) ? 'Load a song on each deck.'
    : decks.filter((d) => d.playing).length !== 1 ? 'Play one song and leave the other paused at its starting point.'
    : decks.some((d) => d.loop_state?.active) ? 'Exit the loop to mix.'
    : state.ramps.some((r) => r.param.kind !== 'master_volume') ? 'Wait for the current fade to finish.'
    : decks.some((d) => d.volume === 0) ? 'Raise both channel faders.'
    : null
  const start = (outro: boolean) => void sendCommand({ type: 'auto_mix', outro }, { source: 'agent' })
  return (
    <div className="space-y-2 border-b border-line p-3 text-[11px] leading-relaxed text-muted">
      {mix ? (
        <>
          <div className="flex items-center justify-between font-semibold text-master">
            <span>{styles[mix.style][0]} · {mix.from === 'a' ? 'A → B' : 'B → A'}</span>
            <span className="tabular">{mix.starts_in > 0 ? `In ${Math.ceil(mix.starts_in)} beats` : `${Math.round(mix.progress * 100)}%`}</span>
          </div>
          <div className="h-1 overflow-hidden rounded-full bg-master/15">
            <div className="h-full bg-master" style={{ width: `${mix.progress * 100}%` }} />
          </div>
          <p>{styles[mix.style][1]}</p>
          <p className="tabular text-fg">Entry at {Math.floor(mix.cue_seconds / 60)}:{(mix.cue_seconds % 60).toFixed(2).padStart(5, '0')} · {Math.round(mix.beats)} beats</p>
          <Button className="w-full" onClick={() => void sendCommand({ type: 'cancel_mix' }, { source: 'agent' })}>Cancel mix</Button>
        </>
      ) : (
        <>
          <p className="truncate font-semibold text-fg">{hint ? 'Set up a transition' : `Next · ${next?.track?.title}`}</p>
          <p>{hint ?? 'Auto DJ skips quiet intros and picks a transition to suit both songs. Start on the next bar or wait for the outro.'}</p>
          <div className="grid grid-cols-2 gap-2">
            <Button disabled={!!hint} className="border-master/40 bg-master/15 text-master" onClick={() => start(false)}>Mix now</Button>
            <Button disabled={!!hint} onClick={() => start(true)}>At outro</Button>
          </div>
        </>
      )}
    </div>
  )
}

function ActivityLog({ className }: { className?: string }) {
  const entries = useEngine((s) => s.activity)
  const activity = entries.filter((entry) => entry.kind === 'command')
  const scroller = useRef<HTMLDivElement>(null)
  const stick = useRef(true)
  useEffect(() => {
    const el = scroller.current
    if (el && stick.current) el.scrollTop = el.scrollHeight
  }, [entries])
  return (
    <div className={cn('flex flex-col', className)}>
      <div className="flex items-center justify-between px-3 pt-2 pb-1">
        <span className="label">Activity</span>
        <button type="button" onClick={clearActivity} className="text-faint hover:text-fg" aria-label="Clear activity log">
          <Trash2 className="size-3" />
        </button>
      </div>
      <div
        ref={scroller}
        onScroll={(e) => {
          const el = e.currentTarget
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40
        }}
        className="scrollbar-thin flex-1 overflow-auto px-2 pb-2"
      >
        {activity.length === 0 && <div className="px-1 py-4 text-center text-[11px] text-faint">Your deck moves will appear here.</div>}
        {activity.map((e) => (
          <ActivityRow key={e.id} entry={e} />
        ))}
      </div>
    </div>
  )
}

function ActivityRow({ entry: e }: { entry: ActivityEntry }) {
  const Icon = SOURCE_ICON[e.source]
  const time = new Date(e.ts).toLocaleTimeString([], { hour12: false })
  return (
    <div className="flex items-start gap-2 rounded px-1 py-[3px] text-[11px] hover:bg-raised/60">
      <Icon
        className={cn(
          'mt-0.5 size-3 shrink-0',
          e.level === 'error' ? 'text-danger' : e.level === 'warn' ? 'text-warn' : e.source === 'agent' ? 'text-master' : 'text-faint',
        )}
      />
      <div className="min-w-0 flex-1">
        <span className={cn('break-words', e.level === 'error' ? 'text-danger' : e.kind === 'log' ? 'text-muted' : 'text-fg/90')}>{e.text}</span>
        {e.count > 1 && <span className="ml-1 rounded bg-raised-2 px-1 font-mono text-[9px] text-muted">×{e.count}</span>}
        {e.error && <div className="text-[10px] text-danger/80">{e.command?.type === 'auto_mix' ? 'Couldn’t start the mix. Check that both songs have enough time left.' : 'Couldn’t complete that action.'}</div>}
      </div>
      <span className="shrink-0 font-mono text-[9px] text-faint tabular">{time}</span>
    </div>
  )
}
