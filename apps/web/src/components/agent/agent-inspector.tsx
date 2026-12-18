import { ArrowLeft, Bot, Brain, Check, ChevronRight, Copy, Loader2, Minus, RotateCcw, X } from 'lucide-react'
import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { Button } from '@/components/ui/button'
import { agentStore, useAgent } from '@/lib/agent'
import { formatDuration, mainTurns, previewOf, printValue, proposalOf, refreshWork, stepsOf, useWork, watchWork } from '@/lib/agent-work'
import type { AgentActivityEntry } from '@/lib/protocol'
import { cn } from '@/lib/utils'

/** Longer payloads start cut off, so one huge tool result can't freeze the panel. */
const PAYLOAD_LIMIT = 12_000

const STATUS_TEXT = { running: 'Running', done: 'Done', error: 'Failed', interrupted: 'Interrupted' } as const

/**
 * Everything the AI DJ did behind its replies. Lives on top of the conversation, which stays
 * mounted underneath and keeps its scroll position. Only mounted while open.
 */
export function AgentInspector({ id, onClose }: { id: string; onClose: () => void }) {
  const entries = useWork((s) => s.entries)
  const [focusId, setFocusId] = useState<number | null>(null)
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set())
  const root = useRef<HTMLElement>(null)
  const title = useRef<HTMLHeadingElement>(null)
  const scroller = useRef<HTMLDivElement>(null)
  const stick = useRef(true)
  const returnTo = useRef<number | null>(null)

  useEffect(() => watchWork(), [])

  // A specialist can drop out of the bounded history while it is open.
  const specialist = focusId === null ? undefined : entries?.find((e) => e.id === focusId)
  const viewing = specialist?.id ?? null

  // Move focus with the view: to the heading going in, back to the row coming out.
  useEffect(() => {
    const row = returnTo.current === null ? null : root.current?.querySelector<HTMLElement>(`[data-entry="${returnTo.current}"]`)
    returnTo.current = null
    if (row) row.focus()
    else title.current?.focus({ preventScroll: true })
  }, [viewing])

  // The main log follows new steps like a terminal, until you scroll up or open something.
  useLayoutEffect(() => {
    const el = scroller.current
    if (!el) return
    if (viewing !== null) {
      stick.current = false
      el.scrollTop = 0
    }
  }, [viewing])
  useLayoutEffect(() => {
    const el = scroller.current
    if (el && stick.current) el.scrollTop = el.scrollHeight
  }, [entries])

  const toggle = useCallback((key: string) => {
    stick.current = false
    setExpanded((old) => {
      const next = new Set(old)
      if (!next.delete(key)) next.add(key)
      return next
    })
  }, [])
  const open = useCallback((entry: number) => setFocusId(entry), [])
  const back = () => {
    returnTo.current = viewing
    setFocusId(null)
  }

  const onKeyDown = (e: KeyboardEvent) => {
    // Arrows scroll the log instead of nudging the decks.
    if (e.key.startsWith('Arrow')) e.stopPropagation()
    if (e.key !== 'Escape') return
    e.stopPropagation()
    e.preventDefault()
    if (viewing !== null) back()
    else onClose()
  }

  return (
    <section ref={root} id={id} aria-labelledby={`${id}-title`} onKeyDown={onKeyDown} className="absolute inset-0 z-10 flex flex-col bg-panel text-xs">
      <header className="flex h-9 shrink-0 items-center gap-1 border-b border-line pr-1.5 pl-1.5">
        {specialist ? (
          <Button variant="ghost" size="icon-xs" className="max-md:size-9" onClick={back} aria-label="Back to the work log">
            <ArrowLeft className="size-3.5" />
          </Button>
        ) : (
          <span className="w-1.5" />
        )}
        <h2 ref={title} id={`${id}-title`} tabIndex={-1} className="min-w-0 flex-1 truncate font-semibold text-fg outline-none">
          {specialist ? 'DJ specialist' : 'Work log'}
        </h2>
        <Refreshing />
        <Button variant="ghost" size="icon-xs" className="max-md:size-9" onClick={onClose} aria-label="Close the work log">
          <X className="size-3.5" />
        </Button>
      </header>
      <div
        ref={scroller}
        tabIndex={0}
        aria-label={specialist ? 'Specialist steps' : 'Steps'}
        onScroll={(e) => {
          const el = e.currentTarget
          stick.current = viewing === null && el.scrollHeight - el.scrollTop - el.clientHeight < 24
        }}
        className="scrollbar-thin min-h-0 flex-1 overflow-y-auto overscroll-contain px-1.5 pb-3 focus-visible:-outline-offset-2"
      >
        {specialist && entries ? (
          <SpecialistView specialist={specialist} entries={entries} expanded={expanded} onToggle={toggle} />
        ) : (
          <MainView entries={entries} expanded={expanded} onToggle={toggle} onOpen={open} />
        )}
      </div>
      <Trouble />
    </section>
  )
}

function Refreshing() {
  const loading = useWork((s) => s.loading && s.entries !== null)
  if (!loading) return null
  return <Loader2 aria-hidden className="mr-1 size-3 shrink-0 text-faint motion-safe:animate-spin" />
}

/** Shown under a log that is on screen but could not be brought up to date. */
function Trouble() {
  const error = useWork((s) => (s.entries !== null && !s.unsupported ? s.error : null))
  const live = useAgent((s) => s.live)
  if (!error && live) return null
  return (
    <div role="status" className="flex shrink-0 items-center gap-2 border-t border-line bg-raised/60 px-3 py-1.5 text-[11px] text-muted">
      <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{live ? `Couldn’t refresh. ${error}` : 'Not connected. Showing the last steps received.'}</span>
      {live && (
        <Button variant="ghost" size="xs" className="max-md:h-9" onClick={refreshWork}>
          <RotateCcw className="size-3" /> Retry
        </Button>
      )}
    </div>
  )
}

function Empty({ title, children, retry = false }: { title: string; children: ReactNode; retry?: boolean }) {
  return (
    <div className="px-2 py-8 text-center leading-relaxed">
      <p className="font-semibold text-fg">{title}</p>
      <p className="mx-auto mt-0.5 max-w-64 text-muted [overflow-wrap:anywhere]">{children}</p>
      {retry && <Button className="mt-3" onClick={refreshWork}><RotateCcw className="size-3" /> Try again</Button>}
    </div>
  )
}

interface Folding {
  expanded: ReadonlySet<string>
  onToggle: (key: string) => void
}

function MainView({ entries, expanded, onToggle, onOpen }: Folding & { entries: AgentActivityEntry[] | null; onOpen: (id: number) => void }) {
  const error = useWork((s) => s.error)
  const unsupported = useWork((s) => s.unsupported)
  const total = useAgent((s) => s.agent?.activity_count ?? 0)
  const turns = useMemo(() => mainTurns(entries ?? []), [entries])
  // Requests exist before the work they cause, so reading them when the steps change is enough.
  const asked = useMemo(() => {
    const messages = agentStore.getState().agent?.messages ?? []
    return new Map(turns.map((t) => [t.key, messages.find((m) => m.id === t.messageId && m.role === 'user')?.text]))
  }, [turns])
  const counts = useMemo(() => {
    const map = new Map<number, number>()
    for (const e of entries ?? []) if (e.parent_id !== null) map.set(e.parent_id, (map.get(e.parent_id) ?? 0) + 1)
    return map
  }, [entries])

  if (unsupported) return <Empty title="No work log on this engine">Update and restart the engine to see tool calls and thinking notes here.</Empty>
  if (entries === null) {
    if (error) return <Empty title="Couldn’t load the work log" retry>{error}</Empty>
    return <p role="status" className="flex items-center justify-center gap-2 py-8 text-muted"><Loader2 className="size-3.5 motion-safe:animate-spin" /> Loading…</p>
  }
  if (entries.length === 0) return <Empty title="Nothing yet">Tool calls and thinking notes show up here while the DJ works.</Empty>

  return (
    <>
      {total > entries.length && <p className="px-2 pt-2 text-[11px] text-faint">Showing the latest {entries.length} of {total} steps.</p>}
      {turns.map((turn) => {
        const request = asked.get(turn.key)
        return (
          <section key={turn.key} aria-label={turn.messageId === null ? 'Work it started by itself' : `Work for: ${request ?? 'an earlier request'}`}>
            <h3 className="flex items-center gap-2 px-2 pt-3 pb-1 text-[11px] text-faint">
              <span className="min-w-0 truncate">{turn.messageId === null ? 'On its own' : request ? `“${request}”` : 'Earlier request'}</span>
              <span aria-hidden className="h-px min-w-4 flex-1 bg-line" />
            </h3>
            <ol>
              {turn.entries.map((e) =>
                e.kind === 'specialist' ? (
                  <SpecialistCard key={e.id} entry={e} steps={counts.get(e.id) ?? 0} onOpen={onOpen} />
                ) : (
                  <Step key={e.id} entry={e} open={expanded.has(String(e.id))} onToggle={onToggle} />
                ),
              )}
            </ol>
          </section>
        )
      })}
    </>
  )
}

function SpecialistView({ specialist: s, entries, expanded, onToggle }: Folding & { specialist: AgentActivityEntry; entries: AgentActivityEntry[] }) {
  const steps = useMemo(() => stepsOf(entries, s.id), [entries, s.id])
  const { title, idea } = proposalOf(s)
  const elapsed = useElapsed(s)
  const key = (part: string) => `${s.id}:${part}`
  return (
    <>
      <div className="px-2 pt-3 pb-2 leading-relaxed">
        <p className="flex items-center gap-1.5 text-[11px] text-muted">
          <Glyph entry={s} />
          <span className={cn(s.status === 'error' && 'text-danger')}>{STATUS_TEXT[s.status]}</span>
          {elapsed !== null && <span className="tabular">· {formatDuration(elapsed)}</span>}
          <span>· {new Date(s.at_ms).toLocaleTimeString([], { hour12: false })}</span>
        </p>
        <p className="mt-1 text-[13px] font-semibold text-fg [overflow-wrap:anywhere]">{title ?? (s.status === 'running' ? 'Working on a plan…' : 'No plan came back')}</p>
        {idea && <p className="text-muted [overflow-wrap:anywhere]">{idea}</p>}
      </div>
      <ol>
        <Fold fold={key('brief')} title="Brief from the DJ" preview={s.brief ? s.brief.replace(/\s+/g, ' ') : 'No brief recorded'} open={expanded.has(key('brief'))} onToggle={onToggle}>
          {s.brief ? <Payload label="Prompt" value={s.brief} /> : <p className="text-muted">The engine didn’t record a prompt for this run.</p>}
        </Fold>
        <Fold fold={key('input')} title="Request" mono={false} preview={previewInput(s)} open={expanded.has(key('input'))} onToggle={onToggle}>
          {s.summary && <p className="text-fg/85 [overflow-wrap:anywhere]">{s.summary}</p>}
          <Payload label="Input" value={s.input} />
        </Fold>
      </ol>
      <h3 className="flex items-center gap-2 px-2 pt-3 pb-1 text-[11px] text-faint">
        Steps
        <span aria-hidden className="h-px flex-1 bg-line" />
      </h3>
      {steps.length === 0 && <p className="px-2 py-1 text-muted">{s.status === 'running' ? 'Nothing yet.' : 'No steps were recorded.'}</p>}
      <ol>
        {steps.map((e) => (
          <Step key={e.id} entry={e} open={expanded.has(String(e.id))} onToggle={onToggle} />
        ))}
        {s.status !== 'running' && s.output != null && (
          <Fold fold={key('output')} title={s.status === 'error' ? 'Error' : 'Result'} preview={title ?? ''} open={expanded.has(key('output'))} onToggle={onToggle}>
            <Payload label="Output" value={s.output} failed={s.status === 'error'} />
          </Fold>
        )}
      </ol>
    </>
  )
}

const previewInput = (s: AgentActivityEntry) => previewOf({ ...s, kind: 'tool', summary: null })

/** A running step counts up; a finished one shows what the engine measured. */
function useElapsed(e: AgentActivityEntry): number | null {
  const running = e.status === 'running' && e.duration_ms === null
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (!running) return
    const t = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(t)
  }, [running])
  return e.duration_ms ?? (running ? Math.max(0, now - e.at_ms) : null)
}

function Glyph({ entry: e }: { entry: AgentActivityEntry }) {
  const cls = 'size-3.5 shrink-0'
  if (e.status === 'running') return <Loader2 aria-hidden className={cn(cls, 'text-master motion-safe:animate-spin')} />
  if (e.status === 'error') return <X aria-hidden className={cn(cls, 'text-danger')} />
  if (e.status === 'interrupted') return <Minus aria-hidden className={cn(cls, 'text-warn')} />
  if (e.kind === 'summary') return <Brain aria-hidden className={cn(cls, 'text-faint')} />
  if (e.kind === 'specialist') return <Bot aria-hidden className={cn(cls, 'text-master')} />
  return <Check aria-hidden className={cn(cls, 'text-faint')} />
}

/** One collapsible row. Its content is only built while open. */
function Fold({ fold, entry, glyph, title, mono = false, meta, preview, open, onToggle, children }: {
  fold: string
  entry?: number
  glyph?: ReactNode
  title: string
  mono?: boolean
  meta?: ReactNode
  preview: string
  open: boolean
  onToggle: (key: string) => void
  children: ReactNode
}) {
  const panel = useId()
  return (
    <li>
      <button
        type="button"
        data-entry={entry}
        aria-expanded={open}
        aria-controls={open ? panel : undefined}
        onClick={() => onToggle(fold)}
        className="flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left hover:bg-raised/60 focus-visible:-outline-offset-2 max-md:py-2.5"
      >
        <span className="flex h-4 w-3.5 shrink-0 items-center">
          {glyph ?? <ChevronRight aria-hidden className={cn('size-3.5 text-faint transition-transform', open && 'rotate-90')} />}
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex items-baseline gap-2">
            <span className={cn('min-w-0 truncate text-fg/90', mono && 'font-mono text-[11px]')}>{title}</span>
            {meta}
          </span>
          {!open && preview && <span className="block truncate text-[11px] text-muted">{preview}</span>}
        </span>
        {glyph && <ChevronRight aria-hidden className={cn('mt-0.5 size-3 shrink-0 text-faint transition-transform', open && 'rotate-90')} />}
      </button>
      {open && (
        <div id={panel} className="mt-0.5 mr-2 mb-2 ml-[30px] space-y-2">
          {children}
        </div>
      )}
    </li>
  )
}

function Meta({ entry: e }: { entry: AgentActivityEntry }) {
  const elapsed = useElapsed(e)
  return (
    <span className={cn('ml-auto shrink-0 text-[10px] text-faint tabular', e.status === 'error' && 'text-danger', e.status === 'interrupted' && 'text-warn')}>
      {e.status === 'error' || e.status === 'interrupted' ? STATUS_TEXT[e.status] : elapsed !== null ? formatDuration(elapsed) : ''}
      {e.status === 'running' && <span className="sr-only"> running</span>}
    </span>
  )
}

const Step = memo(function Step({ entry: e, open, onToggle }: { entry: AgentActivityEntry; open: boolean; onToggle: (key: string) => void }) {
  const thought = e.kind === 'summary'
  return (
    <Fold
      fold={String(e.id)}
      entry={e.id}
      glyph={<Glyph entry={e} />}
      title={thought ? 'Thinking' : e.name}
      mono={!thought}
      meta={<Meta entry={e} />}
      preview={previewOf(e)}
      open={open}
      onToggle={onToggle}
    >
      {e.summary && <p className="leading-relaxed whitespace-pre-wrap text-fg/85 [overflow-wrap:anywhere]">{e.summary}</p>}
      {!thought && (
        <>
          {e.input != null && <Payload label="Input" value={e.input} />}
          {e.output != null
            ? <Payload label={e.status === 'error' ? 'Error' : 'Output'} value={e.output} failed={e.status === 'error'} />
            : <p className="text-[11px] text-faint">{e.status === 'running' ? 'Waiting for the result…' : 'No output.'}</p>}
        </>
      )}
      <p className="text-[10px] text-faint tabular">
        {new Date(e.at_ms).toLocaleTimeString([], { hour12: false })}
        {e.duration_ms !== null && ` · ${formatDuration(e.duration_ms)}`}
      </p>
    </Fold>
  )
})

const SpecialistCard = memo(function SpecialistCard({ entry: e, steps, onOpen }: { entry: AgentActivityEntry; steps: number; onOpen: (id: number) => void }) {
  const preview = previewOf(e)
  return (
    <li className="py-1">
      <button
        type="button"
        data-entry={e.id}
        onClick={() => onOpen(e.id)}
        aria-label={`Open the transition specialist${preview ? `: ${preview}` : ''}`}
        className="flex w-full items-start gap-2 rounded-md border border-line-2 bg-raised/50 px-2 py-1.5 text-left hover:border-master/50 hover:bg-raised focus-visible:-outline-offset-2 max-md:py-2.5"
      >
        <span className="flex h-4 w-3.5 shrink-0 items-center"><Glyph entry={e} /></span>
        <span className="min-w-0 flex-1">
          <span className="flex items-baseline gap-2">
            <span className="min-w-0 truncate font-semibold text-fg">Transition specialist</span>
            <Meta entry={e} />
          </span>
          <span className="block truncate text-[11px] text-muted">
            {preview || e.name}
            {steps > 0 && ` · ${steps} ${steps === 1 ? 'step' : 'steps'}`}
          </span>
        </span>
        <ChevronRight aria-hidden className="mt-0.5 size-3.5 shrink-0 text-muted" />
      </button>
    </li>
  )
})

function Payload({ label, value, failed = false }: { label: string; value: unknown; failed?: boolean }) {
  const text = useMemo(() => printValue(value), [value])
  const [all, setAll] = useState(false)
  const [copied, setCopied] = useState(false)
  const long = text.length > PAYLOAD_LIMIT
  const copy = () => {
    void navigator.clipboard?.writeText(text).then(() => {
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1500)
    }, () => {})
  }
  return (
    <div>
      <div className="flex items-center justify-between">
        <span className="label">{label}</span>
        <button type="button" onClick={copy} className="flex items-center gap-1 rounded px-1 py-0.5 text-[10px] text-faint hover:text-fg max-md:min-h-8">
          {copied ? <Check className="size-3" /> : <Copy className="size-3" />}
          <span aria-live="polite">{copied ? 'Copied' : 'Copy'}</span>
        </button>
      </div>
      <pre
        tabIndex={0}
        aria-label={label}
        className={cn(
          'scrollbar-thin max-h-64 overflow-auto rounded-md border border-line bg-black/30 px-2 py-1.5 font-mono text-[11px] leading-relaxed whitespace-pre-wrap text-fg/85 [overflow-wrap:anywhere] focus-visible:-outline-offset-2',
          failed && 'border-danger/30 text-danger',
        )}
      >
        {long && !all ? `${text.slice(0, PAYLOAD_LIMIT)}…` : text}
      </pre>
      {long && !all && (
        <Button variant="ghost" size="xs" className="mt-1 max-md:h-9" onClick={() => setAll(true)}>
          Show all {Math.round(text.length / 1000)}k characters
        </Button>
      )}
    </div>
  )
}
