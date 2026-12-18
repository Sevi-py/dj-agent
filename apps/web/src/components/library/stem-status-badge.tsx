import { AlertTriangle, AudioLines, Check, Loader2 } from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import type { Job, Track } from '@/lib/protocol'
import { useSeparateStems } from '@/lib/queries'

export function StemStatusCell({ track, job }: { track: Track; job: Job | undefined }) {
  const separate = useSeparateStems()
  const s = track.stems
  if (s === 'ready')
    return (
      <Badge variant="ok">
        <Check className="size-2.5" /> Stems
      </Badge>
    )
  if (s === 'queued' || s === 'running' || separate.isPending)
    return (
      <Badge variant="deck" className="[--deck:var(--color-deck-a)] [--deck-dim:rgb(34_211_238/0.12)]">
        <Loader2 className="size-2.5 animate-spin" />
        {s === 'queued' ? 'Queued' : `${Math.round((job?.progress ?? 0) * 100)}%`}
      </Badge>
    )
  return (
    <button
      type="button"
      title={s === 'failed' ? (job?.error ?? 'Separation failed — click to retry') : 'Separate stems'}
      onClick={(e) => {
        e.stopPropagation()
        separate.mutate(track.id)
      }}
      className="inline-flex items-center gap-1 rounded-[5px] border border-line-2 px-1.5 py-px text-[10px] leading-4 font-semibold text-muted transition-colors hover:border-deck-a/60 hover:text-deck-a"
    >
      {s === 'failed' ? <AlertTriangle className="size-2.5 text-danger" /> : <AudioLines className="size-2.5" />}
      {s === 'failed' ? 'Retry' : 'Separate'}
    </button>
  )
}
