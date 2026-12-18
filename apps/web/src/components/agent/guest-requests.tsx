import { PhoneCall, X } from 'lucide-react'
import { dismissRequest, useAgent } from '@/lib/agent'
import type { SongRequest } from '@/lib/protocol'

const NONE: SongRequest[] = []

/** Songs guests asked for by phone. The DJ works through them; the person at the mixer can veto. */
export function GuestRequests() {
  const requests = useAgent((s) => s.agent?.requests ?? NONE)
  const next = useAgent((s) => s.agent?.queue[0]?.title)
  if (requests.length === 0) return null
  return (
    <section aria-label="Guest requests" className="flex max-h-[30%] shrink-0 flex-col border-b border-line bg-black/20">
      <h2 className="flex items-center gap-1.5 px-3 py-2 text-[11px] font-semibold text-muted">
        <PhoneCall className="size-3" /> Guest requests
      </h2>
      <ol className="scrollbar-thin min-h-0 space-y-2 overflow-y-auto px-3 pb-2.5">
        {requests.map((r) => (
          <li key={r.id} className="flex items-start gap-2 text-xs leading-relaxed">
            <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
              <span className="font-semibold text-fg">{r.title}</span>
              {r.artist && <span className="text-muted"> · {r.artist}</span>}
              {(r.from || r.note) && (
                <p className="text-muted">{[r.from, r.note && `“${r.note}”`].filter(Boolean).join(': ')}</p>
              )}
            </div>
            {r.planned && <span className="max-w-[45%] text-right text-[11px] text-master">{r.title === next ? 'Up next' : `After ${next}`}</span>}
            <button
              type="button"
              onClick={() => void dismissRequest(r.id)}
              aria-label={`Remove request for ${r.title}`}
              className="shrink-0 rounded p-0.5 text-faint hover:bg-raised hover:text-fg max-md:p-2"
            >
              <X className="size-3.5" />
            </button>
          </li>
        ))}
      </ol>
    </section>
  )
}
