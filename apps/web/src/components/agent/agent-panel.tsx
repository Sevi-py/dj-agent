import { Bot, ChevronRight, Keyboard, MousePointer2, Send, Server, Sparkles, Trash2 } from 'lucide-react'
import { useEffect, useRef } from 'react'
import { Button } from '@/components/ui/button'
import { clearActivity, useEngine, type ActivityEntry, type ActivitySource } from '@/lib/store'
import { useUi } from '@/lib/ui-store'
import { cn } from '@/lib/utils'

const SOURCE_ICON: Record<ActivitySource, typeof Bot> = {
  ui: MousePointer2,
  keyboard: Keyboard,
  agent: Bot,
  engine: Server,
}

/**
 * Right-hand side panel. For now a live activity log (everything sent through `sendCommand`
 * plus engine `log` messages); the AI agent chat will live in this slot later.
 */
export function AgentPanel() {
  const open = useUi((s) => s.agentPanelOpen)
  const toggle = useUi((s) => s.toggleAgentPanel)
  if (!open) return null
  return (
    <aside className="flex w-[300px] shrink-0 flex-col border-l border-line bg-panel/60 2xl:w-[340px]">
      <div className="flex h-10 items-center justify-between border-b border-line px-3">
        <div className="flex items-center gap-2 text-xs font-semibold">
          <Sparkles className="size-3.5 text-master" /> Agent
          <span className="rounded bg-master/15 px-1.5 py-px text-[9px] font-semibold text-master">SOON</span>
        </div>
        <Button variant="ghost" size="icon-xs" onClick={toggle} aria-label="Collapse agent panel">
          <ChevronRight className="size-3.5" />
        </Button>
      </div>
      <div className="border-b border-line p-3">
        <div className="rounded-lg border border-dashed border-line-2 bg-black/20 p-3 text-[11px] leading-relaxed text-muted">
          The DJ agent will appear here and drive the decks through the same command stream you see below.
        </div>
      </div>
      <ActivityLog className="min-h-0 flex-1" />
      <div className="border-t border-line p-2">
        <div className="flex items-center gap-1.5 rounded-md border border-line-2 bg-black/30 px-2 opacity-60">
          <input disabled placeholder="Ask the agent to mix…" className="h-8 flex-1 bg-transparent text-xs placeholder:text-faint focus:outline-none" />
          <Send className="size-3.5 text-faint" />
        </div>
      </div>
    </aside>
  )
}

function ActivityLog({ className }: { className?: string }) {
  const activity = useEngine((s) => s.activity)
  const scroller = useRef<HTMLDivElement>(null)
  const stick = useRef(true)
  useEffect(() => {
    const el = scroller.current
    if (el && stick.current) el.scrollTop = el.scrollHeight
  }, [activity])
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
        {activity.length === 0 && <div className="px-1 py-4 text-center text-[11px] text-faint">Commands and engine events will show up here.</div>}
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
        {e.error && <div className="text-[10px] text-danger/80">{e.error}</div>}
      </div>
      <span className="shrink-0 font-mono text-[9px] text-faint tabular">{time}</span>
    </div>
  )
}
