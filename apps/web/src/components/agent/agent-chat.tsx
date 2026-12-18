import { AlertTriangle, ArrowDown, ArrowUp, ChevronDown, Infinity as InfinityIcon, ListTree, Loader2, RotateCcw, WifiOff, X } from 'lucide-react'
import { lazy, memo, Suspense, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from 'react'
import { GuestRequests } from './guest-requests'
import { Button } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import {
  agentActivity,
  dismissMessage,
  isDelivered,
  retryMessage,
  sendMessage,
  setContinuous,
  setDraft,
  useAgent,
  type OutgoingMessage,
} from '@/lib/agent'
import { connection } from '@/lib/connection'
import type { AgentTransition } from '@/lib/protocol'
import { useEngine } from '@/lib/store'
import { useUi } from '@/lib/ui-store'
import { cn } from '@/lib/utils'

// Keep the deck controls independent of the Markdown parser on first load.
const ReplyMarkdown = lazy(() => import('./reply-markdown').then(({ ReplyMarkdown }) => ({ default: ReplyMarkdown })))
// Nothing of the work log is loaded, fetched or rendered until it is opened.
const AgentInspector = lazy(() => import('./agent-inspector').then(({ AgentInspector }) => ({ default: AgentInspector })))

const INSPECTOR_ID = 'agent-work-log'

type Link = 'ready' | 'offline' | 'connecting' | 'unsupported' | 'unconfigured'

const SUGGESTIONS = [
  'Start a warm, groovy house set',
  'Surprise me with a wild transition',
  'Mash up two tracks for most of a song',
]

/** Whether the AI DJ can take requests right now, and if not, why. */
function useLink(): Link {
  const status = useEngine((s) => s.connection)
  const live = useAgent((s) => s.live)
  const configured = useAgent((s) => s.agent?.configured ?? true)
  const waiting = status === 'open' && !live
  const [gaveUp, setGaveUp] = useState(false)
  useEffect(() => {
    if (!waiting) return
    // The engine sends the chat right after connecting. Older engines never do.
    const t = window.setTimeout(() => setGaveUp(true), 4000)
    return () => {
      window.clearTimeout(t)
      setGaveUp(false)
    }
  }, [waiting])
  if (status === 'closed') return 'offline'
  if (!live) return waiting && gaveUp ? 'unsupported' : 'connecting'
  return configured ? 'ready' : 'unconfigured'
}

export function AgentChat() {
  const link = useLink()
  const [inspecting, setInspecting] = useState(false)
  const inspect = useRef<HTMLButtonElement>(null)
  const closeInspector = () => {
    setInspecting(false)
    inspect.current?.focus()
  }
  return (
    <>
      <StatusBar link={link} inspecting={inspecting} onInspect={() => setInspecting((v) => !v)} inspectRef={inspect} />
      <div className="relative flex min-h-0 flex-1 flex-col">
        {/* Stays mounted under the work log, so the conversation keeps its place. */}
        <div inert={inspecting} className="flex min-h-0 flex-1 flex-col">
          <LinkNotice link={link} />
          <Queue stale={link !== 'ready'} />
          <GuestRequests />
          <Conversation link={link} />
        </div>
        {inspecting && (
          <Suspense fallback={null}>
            <AgentInspector id={INSPECTOR_ID} onClose={closeInspector} />
          </Suspense>
        )}
      </div>
      <Problem />
      <Composer link={link} />
    </>
  )
}

function StatusBar({ link, inspecting, onInspect, inspectRef }: {
  link: Link
  inspecting: boolean
  onInspect: () => void
  inspectRef: RefObject<HTMLButtonElement | null>
}) {
  const status = useAgent((s) => s.agent?.status ?? '')
  const enabled = useAgent((s) => s.enabling ?? s.agent?.enabled ?? false)
  const busy = useAgent((s) => s.enabling !== null)
  const activity = link === 'ready' ? agentActivity(status) : 'idle'
  const readable = status.replaceAll('_', ' ').trim()
  const text = {
    // With continuous mode off it still answers, so "Off" would be misleading.
    ready: /^(idle|off)?$/i.test(readable) ? 'Ready' : readable[0].toUpperCase() + readable.slice(1),
    offline: 'Offline',
    connecting: 'Connecting…',
    unsupported: 'Unavailable',
    unconfigured: 'Not set up',
  }[link]
  return (
    <div className="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2">
      <div role="status" className="flex min-w-0 flex-1 items-center gap-2 text-xs font-medium text-fg" title={text}>
        <span
          className={cn(
            'size-2 shrink-0 rounded-full bg-faint',
            link === 'ready' && 'bg-ok',
            activity === 'mixing' && 'bg-master',
            (activity === 'thinking' || activity === 'preparing') && 'bg-master motion-safe:animate-pulse',
            activity === 'sleeping' && 'bg-deck-a',
            link === 'offline' && 'bg-danger',
          )}
        />
        <span className="truncate">{text}</span>
      </div>
      <Tooltip content="Work log: tool calls, thinking notes and specialists" side="bottom">
        <button
          ref={inspectRef}
          type="button"
          aria-label="Work log"
          aria-expanded={inspecting}
          aria-controls={inspecting ? INSPECTOR_ID : undefined}
          onClick={onInspect}
          className={cn(
            'no-select flex size-6 shrink-0 items-center justify-center rounded-md text-muted hover:bg-raised hover:text-fg max-md:size-9',
            inspecting && 'bg-raised text-master hover:text-master',
          )}
        >
          <ListTree className="size-3.5" />
        </button>
      </Tooltip>
      <Tooltip content="Keeps choosing songs and mixing them until you turn it off" side="bottom">
        <button
          type="button"
          role="switch"
          aria-checked={enabled}
          aria-busy={busy}
          aria-disabled={link !== 'ready' || busy}
          onClick={() => {
            if (link === 'ready') void setContinuous(!enabled)
          }}
          className={cn(
            'no-select flex shrink-0 items-center gap-2 rounded-md py-1 text-xs font-semibold text-muted hover:text-fg aria-disabled:cursor-not-allowed max-md:min-h-9',
            enabled && 'text-master hover:text-master',
            link !== 'ready' && 'opacity-40',
          )}
        >
          <InfinityIcon className="size-3.5" /> Continuous
          <span className={cn('flex h-[18px] w-8 items-center rounded-full border border-line-2 bg-raised-2 p-0.5 transition-colors', enabled && 'border-master bg-master/60')}>
            <span className={cn('size-3 rounded-full bg-muted transition-transform', enabled && 'translate-x-3.5 bg-white')} />
          </span>
        </button>
      </Tooltip>
    </div>
  )
}

const NO_QUEUE: AgentTransition[] = []

/** `start_beat` counts on the grid of the song that is playing when the transition begins. */
function useCountdown(first: AgentTransition | undefined): string | null {
  const beats = useEngine((s) => {
    const playing = s.state?.decks.filter((d) => d.playing) ?? []
    if (!first?.armed || !playing.length) return null
    if (playing.length === 2) return 0
    return Math.max(0, Math.ceil(first.start_beat - playing[0].beat))
  })
  if (first && !first.armed) return 'Proposed'
  if (beats === null) return null
  return beats === 0 ? 'Now' : `In ${beats} ${beats === 1 ? 'beat' : 'beats'}`
}

function Queue({ stale }: { stale: boolean }) {
  const queue = useAgent((s) => s.agent?.queue ?? NO_QUEUE)
  const [open, setOpen] = useState(true)
  const countdown = useCountdown(queue[0])
  if (queue.length === 0) return null
  return (
    <section aria-label="DJ plans" className={cn('flex max-h-[35%] shrink-0 flex-col border-b border-line bg-black/20', stale && 'opacity-50')}>
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="flex items-center justify-between px-3 py-2 text-[11px] font-semibold text-muted hover:text-fg focus-visible:-outline-offset-2"
      >
        {countdown === 'Now' ? 'In the mix' : 'Up next'}
        <ChevronDown className={cn('size-3.5 transition-transform', !open && '-rotate-90')} />
      </button>
      <ol className="scrollbar-thin min-h-0 space-y-2.5 overflow-y-auto px-3 pb-2.5">
        {queue.slice(0, 2).map((t, i) => (
          <li key={`${t.start_beat}:${t.title}`} className="text-xs leading-relaxed">
            {t.mode && t.mode !== 'transition' && (
              <p className="text-[11px] font-medium text-master">
                {t.mode === 'mashup' ? 'Mashup' : 'Live edit'} · {t.length_beats} beats
              </p>
            )}
            <div className="flex items-baseline gap-2">
              <span className={cn('min-w-0 flex-1 font-semibold text-fg [overflow-wrap:anywhere]', !open && 'truncate')}>
                {t.mode === 'mashup' ? `${t.source_title} × ${t.title}` : t.title}
              </span>
              <span className={cn('shrink-0 text-[11px] text-muted tabular', i === 0 && 'text-master')}>{i === 0 ? (countdown ?? 'Next') : 'Then'}</span>
            </div>
            {open && <p className="text-muted [overflow-wrap:anywhere]">{t.idea}</p>}
          </li>
        ))}
      </ol>
    </section>
  )
}

function Conversation({ link }: { link: Link }) {
  const agent = useAgent((s) => s.agent)
  const outbox = useAgent((s) => s.outbox)
  const messages = agent?.messages ?? []
  const outgoing = outbox.filter((m) => !isDelivered(m, agent))
  const scroller = useRef<HTMLDivElement>(null)
  const content = useRef<HTMLDivElement>(null)
  const stick = useRef(true)
  const lastTop = useRef(0)
  const [following, setFollowing] = useState(true)

  const follow = () => {
    stick.current = true
    setFollowing(true)
    const el = scroller.current
    if (el) el.scrollTop = el.scrollHeight
  }

  // Covers streamed text, new messages, the growing composer and the phone keyboard.
  useLayoutEffect(() => {
    const el = scroller.current
    const inner = content.current
    if (!el || !inner) return
    const pin = () => {
      if (stick.current) el.scrollTop = el.scrollHeight
    }
    pin()
    const observer = new ResizeObserver(pin)
    observer.observe(el)
    observer.observe(inner)
    return () => observer.disconnect()
  }, [])

  // Sending always brings you back to the newest message.
  const newest = outbox.at(-1)?.key
  useEffect(() => {
    if (newest) follow()
  }, [newest])

  const onScroll = () => {
    const el = scroller.current
    if (!el) return
    const gap = el.scrollHeight - el.scrollTop - el.clientHeight
    // Any upward scroll stops following, even a small one while text streams in.
    if (gap < 4) stick.current = true
    else if (el.scrollTop < lastTop.current) stick.current = false
    lastTop.current = el.scrollTop
    setFollowing(stick.current)
  }

  // Let the focused log scroll instead of nudging the decks.
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key.startsWith('Arrow')) e.stopPropagation()
  }

  const last = messages.at(-1)
  const activity = link === 'ready' ? agentActivity(agent?.status ?? '') : 'idle'
  const busy = activity === 'thinking' || activity === 'preparing'
  const writing = activity === 'thinking' && last?.role === 'assistant' && outgoing.length === 0
  const empty = messages.length === 0 && outgoing.length === 0

  return (
    <div className="relative min-h-0 flex-1">
      <div
        ref={scroller}
        role="log"
        aria-label="Conversation with the AI DJ"
        // Partial replies would be read out word by word; <Announcer> speaks finished ones.
        aria-live="off"
        tabIndex={0}
        onScroll={onScroll}
        onKeyDown={onKeyDown}
        className="scrollbar-thin h-full overflow-y-auto overscroll-contain focus-visible:-outline-offset-2"
      >
        <div ref={content} className="flex min-h-full flex-col gap-3 p-3 text-[13px] leading-relaxed max-md:text-[15px]">
          {empty && link === 'ready' && <Welcome />}
          {messages.map((m) => (
            <Message key={m.id} role={m.role} text={m.text} writing={writing && m === last} />
          ))}
          {outgoing.map((m) => (
            <Outgoing key={m.key} message={m} canRetry={link === 'ready'} />
          ))}
          {busy && !writing && (
            <div aria-hidden className="flex gap-1 py-1.5">
              {[0, 150, 300].map((ms) => (
                <span key={ms} className="size-1.5 rounded-full bg-master motion-safe:animate-pulse" style={{ animationDelay: `${ms}ms` }} />
              ))}
            </div>
          )}
        </div>
      </div>
      {!following && (
        <Button className="absolute bottom-2 left-1/2 -translate-x-1/2 rounded-full shadow-lg shadow-black/60" onClick={follow}>
          <ArrowDown className="size-3.5" /> Latest
        </Button>
      )}
      <Announcer id={last?.role === 'assistant' ? last.id : null} text={last?.text ?? ''} />
    </div>
  )
}

/** Reads out a reply once its text has stopped changing. Skips what was there on opening. */
function Announcer({ id, text }: { id: number | null; text: string }) {
  const [spoken, setSpoken] = useState('')
  const seen = useRef(`${id}:${text}`)
  useEffect(() => {
    const version = `${id}:${text}`
    if (id === null || version === seen.current) return
    const t = window.setTimeout(() => {
      seen.current = version
      setSpoken(text.replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/[*`#>|]/g, ''))
    }, 1200)
    return () => window.clearTimeout(t)
  }, [id, text])
  return <div aria-live="polite" className="sr-only">{spoken}</div>
}

function Welcome() {
  return (
    <div className="my-auto space-y-3 py-4">
      <div>
        <h2 className="text-sm font-semibold text-fg">What should we play?</h2>
        <p className="text-muted">Ask for a set and I’ll pick and play the opener. You can change direction at any time, even mid-mix.</p>
      </div>
      <div className="flex flex-col items-start gap-1.5">
        {SUGGESTIONS.map((s) => (
          <Button key={s} variant="outline" className="h-auto min-h-8 py-1.5 text-left whitespace-normal text-fg/85 max-md:min-h-10" onClick={() => void sendMessage(s)}>
            {s}
          </Button>
        ))}
      </div>
    </div>
  )
}

function LinkNotice({ link }: { link: Link }) {
  const setView = useUi((s) => s.setAgentView)
  if (link === 'ready' || link === 'connecting') return null
  const [title, body] = {
    offline: ['The engine is offline', 'Reconnecting automatically. You can keep writing; your draft stays here.'],
    unsupported: ['This engine has no AI DJ', 'Update and restart the engine to chat. The mix controls still work.'],
    unconfigured: ['The AI DJ isn’t set up yet', 'Add an API key on the engine and restart it. Until then, you can mix with the manual controls.'],
  }[link]
  return (
    <div className="shrink-0 border-b border-line bg-raised/60 p-3 text-xs leading-relaxed">
      <h2 className="flex items-center gap-2 font-semibold text-fg">
        {link === 'offline' && <WifiOff className="size-3.5 text-danger" />}
        {title}
      </h2>
      <p className="mt-0.5 text-muted">{body}</p>
      {link === 'offline'
        ? <Button className="mt-2" onClick={() => connection.retryNow()}>Reconnect now</Button>
        : <Button className="mt-2" onClick={() => setView('mix')}>Open mix controls</Button>}
    </div>
  )
}

const bubble = 'max-w-[88%] self-end rounded-2xl rounded-br-md bg-master/20 px-3 py-1.5 whitespace-pre-wrap text-fg [overflow-wrap:anywhere]'

const Message = memo(function Message({ role, text, writing }: { role: 'user' | 'assistant'; text: string; writing: boolean }) {
  if (role === 'user') {
    return (
      <div className={bubble}>
        <span className="sr-only">You: </span>
        {text}
      </div>
    )
  }
  return (
    <div>
      <span className="sr-only">AI DJ: </span>
      <Suspense fallback={<div className="whitespace-pre-wrap [overflow-wrap:anywhere]">{text}</div>}>
        <ReplyMarkdown text={text} writing={writing} />
      </Suspense>
    </div>
  )
})

function Outgoing({ message: m, canRetry }: { message: OutgoingMessage; canRetry: boolean }) {
  return (
    <>
      <div className={cn(bubble, 'opacity-60', m.error && 'bg-danger/15 opacity-100')}>
        <span className="sr-only">{m.error ? 'Not sent: ' : 'Sending: '}</span>
        {m.text}
      </div>
      {m.error && (
        <div className="-mt-2 flex max-w-full flex-wrap items-center justify-end gap-1 self-end">
          <span role="alert" className="mr-1 text-xs text-danger [overflow-wrap:anywhere]">{m.error}</span>
          <Button variant="ghost" size="xs" className="max-md:h-9" disabled={!canRetry} onClick={() => void retryMessage(m.key)}>
            <RotateCcw className="size-3" /> Retry
          </Button>
          <Button variant="ghost" size="xs" className="max-md:h-9" onClick={() => dismissMessage(m.key)}>
            <X className="size-3" /> Discard
          </Button>
        </div>
      )}
    </>
  )
}

function Problem() {
  const error = useAgent((s) => s.toggleError ?? (s.live ? s.agent?.error : null) ?? null)
  if (!error) return null
  return (
    <div role="alert" className="scrollbar-thin flex max-h-24 shrink-0 items-start gap-2 overflow-y-auto border-t border-danger/30 bg-danger/10 px-3 py-2 text-xs text-fg">
      <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-danger" />
      <span className="min-w-0 [overflow-wrap:anywhere]">{error}</span>
    </div>
  )
}

function Composer({ link }: { link: Link }) {
  const draft = useAgent((s) => s.draft)
  const sending = useAgent((s) => s.outbox.some((m) => !m.error))
  const activity = useAgent((s) => agentActivity(s.agent?.status ?? ''))
  const focusRequested = useUi((s) => s.composerFocus)
  const input = useRef<HTMLTextAreaElement>(null)
  const ready = link === 'ready'
  const canSend = ready && draft.trim() !== ''

  useEffect(() => {
    if (!focusRequested) return
    input.current?.focus()
    useUi.getState().clearComposerFocus()
  }, [focusRequested])

  const submit = () => {
    if (!canSend) return
    void sendMessage(draft)
    setDraft('')
    input.current?.focus()
  }
  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault()
      submit()
    } else if (e.key === 'Escape') {
      e.currentTarget.blur()
    }
  }

  return (
    <form
      className="shrink-0 border-t border-line p-2.5 pb-[max(0.625rem,env(safe-area-inset-bottom))]"
      onSubmit={(e) => {
        e.preventDefault()
        submit()
      }}
    >
      <div className="flex items-end gap-1.5 rounded-xl border border-line-2 bg-black/30 p-1.5 focus-within:border-master/70">
        {/* Never disabled: losing focus mid-word would send the next keys to the decks. */}
        <textarea
          ref={input}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKeyDown}
          rows={1}
          maxLength={2000} // the engine rejects longer messages
          enterKeyHint="send"
          aria-label="Message the AI DJ"
          aria-keyshortcuts="T"
          placeholder={!ready ? 'Write a message…' : activity === 'idle' ? 'Ask for a song, set or mashup…' : 'Steer the set…'}
          className="scrollbar-thin field-sizing-content max-h-32 min-h-8 min-w-0 flex-1 resize-none bg-transparent px-1.5 py-1.5 text-[13px] leading-5 text-fg outline-none placeholder:text-muted max-md:min-h-9 max-md:text-base"
        />
        <Button
          type="submit"
          size="icon"
          aria-label="Send message"
          disabled={!canSend}
          className="rounded-lg border-master/50 bg-master text-black hover:border-master hover:bg-master hover:brightness-110 max-md:size-9"
        >
          {sending ? <Loader2 className="size-4 motion-safe:animate-spin" /> : <ArrowUp className="size-4" />}
        </Button>
      </div>
    </form>
  )
}
