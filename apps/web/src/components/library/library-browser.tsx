import { ArrowDown, ArrowUp, FolderSync, GripVertical, Loader2, Search, Sparkles, Upload, X } from 'lucide-react'
import { useMemo, useRef, useState, type DragEvent } from 'react'
import { KeyBadge } from '@/components/deck/deck-header'
import { Button } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import { sendCommand } from '@/lib/commands'
import { hasFiles, TRACK_MIME } from '@/lib/dnd'
import { bpmCompatible, camelotCompatible } from '@/lib/music'
import type { DeckId, Job, Track } from '@/lib/protocol'
import { useJobs, useRescan, useTracks, useUploadTracks } from '@/lib/queries'
import { engineStore, getDeck, useEngineShallow } from '@/lib/store'
import { cn, formatTime } from '@/lib/utils'
import { StemStatusCell } from './stem-status-badge'

type SortKey = 'title' | 'artist' | 'bpm' | 'camelot' | 'duration' | 'energy'

const AUDIO_EXT = /\.(mp3|wav|flac|aiff?|m4a|ogg|opus|aac)$/i

function camelotSortValue(c: string | null): number {
  const m = c ? /^(\d{1,2})([AB])$/i.exec(c) : null
  return m ? Number(m[1]) * 2 + (m[2].toUpperCase() === 'B' ? 1 : 0) : 999
}

/** Which deck a double-click should load into: A, unless A is playing and B is idle. */
function defaultTargetDeck(): DeckId {
  const s = engineStore.getState().state
  const a = getDeck(s, 'a')
  const b = getDeck(s, 'b')
  if (a?.playing && !b?.playing) return 'b'
  return 'a'
}

export function LibraryBrowser({ className }: { className?: string }) {
  const { data: tracks, isLoading, isError, error } = useTracks()
  const { data: jobs } = useJobs()
  const upload = useUploadTracks()
  const rescan = useRescan()
  const [query, setQuery] = useState('')
  const [sort, setSort] = useState<{ key: SortKey; dir: 1 | -1 }>({ key: 'title', dir: 1 })
  const [matchesOnly, setMatchesOnly] = useState(false)
  const [fileDrag, setFileDrag] = useState(false)
  const [selected, setSelected] = useState<string | null>(null)
  const fileInput = useRef<HTMLInputElement>(null)

  const master = useEngineShallow((s) => {
    const id = s.state?.master_deck
    const d = id ? getDeck(s.state, id) : null
    return {
      deck: id ?? null,
      camelot: d?.track?.camelot ?? null,
      bpm: d?.track ? Math.round(d.bpm * 10) / 10 : 0,
      trackId: d?.track?.id ?? null,
    }
  })
  const loaded = useEngineShallow((s) => ({
    a: getDeck(s.state, 'a')?.track?.id ?? null,
    b: getDeck(s.state, 'b')?.track?.id ?? null,
  }))

  const jobByTrack = useMemo(() => {
    const m = new Map<string, Job>()
    for (const j of jobs ?? []) {
      const prev = m.get(j.track_id)
      if (!prev || j.id > prev.id) m.set(j.track_id, j)
    }
    return m
  }, [jobs])

  const rows = useMemo(() => {
    const q = query.trim().toLowerCase()
    const list = (tracks ?? []).map((t) => {
      const keyOk = !!master.camelot && camelotCompatible(t.camelot, master.camelot)
      const bpmOk = master.bpm > 0 && bpmCompatible(t.bpm, master.bpm)
      return { t, keyOk, bpmOk, match: keyOk && bpmOk && t.id !== master.trackId }
    })
    const filtered = list.filter(({ t, match }) => {
      if (matchesOnly && !match) return false
      if (!q) return true
      return (
        t.title.toLowerCase().includes(q) ||
        (t.artist ?? '').toLowerCase().includes(q) ||
        (t.camelot ?? '').toLowerCase() === q ||
        (t.key ?? '').toLowerCase().includes(q) ||
        String(Math.round(t.bpm)).startsWith(q)
      )
    })
    const { key, dir } = sort
    filtered.sort((x, y) => {
      const a = x.t
      const b = y.t
      let c = 0
      switch (key) {
        case 'title': c = a.title.localeCompare(b.title); break
        case 'artist': c = (a.artist ?? '').localeCompare(b.artist ?? ''); break
        case 'bpm': c = a.bpm - b.bpm; break
        case 'camelot': c = camelotSortValue(a.camelot) - camelotSortValue(b.camelot); break
        case 'duration': c = a.duration - b.duration; break
        case 'energy': c = a.energy - b.energy; break
      }
      return c * dir
    })
    return filtered
  }, [tracks, query, sort, matchesOnly, master.camelot, master.bpm, master.trackId])

  const matchCount = rows.filter((r) => r.match).length

  const load = (deck: DeckId, id: string) => void sendCommand({ type: 'load', deck, track_id: id })

  const onFiles = (files: FileList | File[] | null) => {
    const list = Array.from(files ?? []).filter((f) => AUDIO_EXT.test(f.name) || f.type.startsWith('audio/'))
    if (list.length) upload.mutate(list)
  }

  const onDragOver = (e: DragEvent) => {
    if (!hasFiles(e.dataTransfer)) return
    e.preventDefault()
    e.dataTransfer.dropEffect = 'copy'
    setFileDrag(true)
  }
  const onDrop = (e: DragEvent) => {
    if (!hasFiles(e.dataTransfer)) return
    e.preventDefault()
    setFileDrag(false)
    onFiles(e.dataTransfer.files)
  }

  const header = (key: SortKey, label: string, cls?: string) => (
    <th className={cn('sticky top-0 z-10 bg-panel-2 px-2 py-1.5 font-semibold', cls)}>
      <button
        type="button"
        onClick={() => setSort((s) => ({ key, dir: s.key === key ? ((-s.dir) as 1 | -1) : 1 }))}
        className={cn('inline-flex items-center gap-1 uppercase hover:text-fg', sort.key === key && 'text-fg')}
      >
        {label}
        {sort.key === key && (sort.dir === 1 ? <ArrowUp className="size-2.5" /> : <ArrowDown className="size-2.5" />)}
      </button>
    </th>
  )

  return (
    <section
      className={cn('panel relative flex min-h-0 flex-col overflow-hidden', className)}
      onDragOver={onDragOver}
      onDragLeave={(e) => {
        if (e.currentTarget.contains(e.relatedTarget as Node | null)) return
        setFileDrag(false)
      }}
      onDrop={onDrop}
    >
      <div className="flex flex-wrap items-center gap-2 border-b border-line px-2.5 py-2">
        <span className="label mr-1">Library</span>
        <div className="relative w-64 max-w-full">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-faint" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                setQuery('')
                e.currentTarget.blur()
              }
              e.stopPropagation()
            }}
            placeholder="Search title, artist, key, BPM…"
            className="h-7 w-full rounded-md border border-line-2 bg-black/40 pr-7 pl-7 text-xs text-fg placeholder:text-faint focus:border-deck-a/60 focus:outline-none"
          />
          {query && (
            <button type="button" onClick={() => setQuery('')} className="absolute top-1/2 right-1.5 -translate-y-1/2 text-faint hover:text-fg" aria-label="Clear search">
              <X className="size-3.5" />
            </button>
          )}
        </div>
        <Tooltip
          content={
            master.camelot
              ? `Tracks harmonically compatible with the master deck (${master.camelot}, ${master.bpm.toFixed(1)} BPM ±6%)`
              : 'Set a master deck with a track to see harmonic matches'
          }
        >
          <Button
            size="sm"
            variant={matchesOnly ? 'default' : 'outline'}
            className={cn(matchesOnly && 'border-ok/50 text-ok')}
            onClick={() => setMatchesOnly((v) => !v)}
            disabled={!master.camelot}
          >
            <Sparkles className="size-3.5" />
            Matches
            <span className="rounded bg-ok/15 px-1 font-mono text-[10px] text-ok">{matchCount}</span>
          </Button>
        </Tooltip>
        <div className="ml-auto flex items-center gap-1.5">
          <span className="mr-1 text-[11px] text-faint tabular">
            {rows.length}/{tracks?.length ?? 0} tracks
          </span>
          <Button size="sm" variant="outline" onClick={() => rescan.mutate()} disabled={rescan.isPending} title="Rescan library folder">
            {rescan.isPending ? <Loader2 className="size-3.5 animate-spin" /> : <FolderSync className="size-3.5" />}
            Rescan
          </Button>
          <Button size="sm" variant="default" onClick={() => fileInput.current?.click()} disabled={upload.isPending}>
            {upload.isPending ? <Loader2 className="size-3.5 animate-spin" /> : <Upload className="size-3.5" />}
            {upload.isPending ? 'Uploading…' : 'Import'}
          </Button>
          <input
            ref={fileInput}
            type="file"
            accept="audio/*,.mp3,.wav,.flac,.aiff,.aif,.m4a,.ogg"
            multiple
            hidden
            onChange={(e) => {
              onFiles(e.target.files)
              e.target.value = ''
            }}
          />
        </div>
      </div>

      <div className="scrollbar-thin min-h-0 flex-1 overflow-auto">
        <table className="w-full table-fixed border-collapse text-xs">
          <colgroup>
            <col className="w-6" />
            <col />
            <col className="w-[18%]" />
            <col className="w-16" />
            <col className="w-16" />
            <col className="w-14" />
            <col className="w-20" />
            <col className="w-24" />
            <col className="w-[136px]" />
          </colgroup>
          <thead className="text-left text-[10px] tracking-wider text-faint">
            <tr>
              <th className="sticky top-0 z-10 bg-panel-2" />
              {header('title', 'Title')}
              {header('artist', 'Artist')}
              {header('bpm', 'BPM', 'text-right')}
              {header('camelot', 'Key')}
              {header('duration', 'Time', 'text-right')}
              {header('energy', 'Energy')}
              <th className="sticky top-0 z-10 bg-panel-2 px-2 py-1.5 font-semibold uppercase">Stems</th>
              <th className="sticky top-0 z-10 bg-panel-2 px-2 py-1.5 text-right font-semibold uppercase">Load</th>
            </tr>
          </thead>
          <tbody>
            {rows.map(({ t, keyOk, bpmOk, match }) => (
              <TrackRow
                key={t.id}
                track={t}
                job={jobByTrack.get(t.id)}
                keyOk={keyOk}
                bpmOk={bpmOk}
                match={match}
                selected={selected === t.id}
                onA={loaded.a === t.id}
                onB={loaded.b === t.id}
                onSelect={() => setSelected(t.id)}
                onLoad={load}
              />
            ))}
          </tbody>
        </table>
        {isLoading && <div className="p-6 text-center text-xs text-faint">Loading library…</div>}
        {isError && (
          <div className="p-6 text-center text-xs text-danger">
            Could not load library: {error instanceof Error ? error.message : 'unknown error'}
          </div>
        )}
        {!isLoading && !isError && rows.length === 0 && (
          <div className="flex flex-col items-center gap-1 p-6 text-center text-xs text-faint">
            <Upload className="size-5" />
            {tracks?.length ? 'No tracks match your filter.' : 'Library is empty — drop audio files here to import.'}
          </div>
        )}
      </div>

      {fileDrag && (
        <div className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center rounded-[10px] border-2 border-dashed border-deck-a/70 bg-deck-a/10 backdrop-blur-[2px]">
          <div className="flex items-center gap-2 rounded-lg bg-panel/95 px-4 py-2.5 text-sm font-semibold text-deck-a shadow-xl">
            <Upload className="size-4" /> Drop audio files to import
          </div>
        </div>
      )}
      {upload.isError && (
        <div className="absolute right-3 bottom-3 rounded-md border border-danger/40 bg-panel px-3 py-1.5 text-xs text-danger shadow-lg">
          Upload failed: {upload.error instanceof Error ? upload.error.message : 'unknown error'}
        </div>
      )}
    </section>
  )
}

function TrackRow({
  track: t,
  job,
  keyOk,
  bpmOk,
  match,
  selected,
  onA,
  onB,
  onSelect,
  onLoad,
}: {
  track: Track
  job: Job | undefined
  keyOk: boolean
  bpmOk: boolean
  match: boolean
  selected: boolean
  onA: boolean
  onB: boolean
  onSelect: () => void
  onLoad: (deck: DeckId, id: string) => void
}) {
  return (
    <tr
      draggable
      onDragStart={(e) => {
        e.dataTransfer.setData(TRACK_MIME, t.id)
        e.dataTransfer.setData('text/plain', `${t.artist ? `${t.artist} - ` : ''}${t.title}`)
        e.dataTransfer.effectAllowed = 'copy'
      }}
      onClick={onSelect}
      onDoubleClick={() => onLoad(defaultTargetDeck(), t.id)}
      className={cn(
        'group h-8 cursor-default border-b border-line/60 transition-colors hover:bg-raised/70',
        selected && 'bg-raised',
        match && 'bg-ok/[0.045] shadow-[inset_2px_0_0_var(--color-ok)]',
      )}
    >
      <td className="pl-1.5 text-faint">
        <GripVertical className="size-3.5 cursor-grab opacity-40 group-hover:opacity-100" />
      </td>
      <td className="truncate px-2">
        <div className="flex items-center gap-1.5 truncate">
          {onA && <DeckDot deck="a" />}
          {onB && <DeckDot deck="b" />}
          <span className="truncate font-medium text-fg">{t.title}</span>
          {!t.analyzed && !t.analysis_error && (
            <span className="flex shrink-0 items-center gap-1 text-[9px] text-warn">
              <Loader2 className="size-2.5 animate-spin" /> analyzing
            </span>
          )}
          {t.analysis_error && (
            <span className="shrink-0 text-[9px] text-danger" title={t.analysis_error}>
              analysis failed
            </span>
          )}
        </div>
      </td>
      <td className="truncate px-2 text-muted">{t.artist ?? '—'}</td>
      <td className={cn('px-2 text-right font-mono tabular', bpmOk ? 'text-ok' : 'text-fg/90')}>{t.bpm > 0 ? t.bpm.toFixed(1) : '—'}</td>
      <td className="px-2">
        <KeyBadge camelot={t.camelot} keyName={t.key} className={cn(!keyOk && 'opacity-70', keyOk && 'ring-1 ring-ok/50')} />
      </td>
      <td className="px-2 text-right font-mono text-muted tabular">{formatTime(t.duration)}</td>
      <td className="px-2">
        <div className="flex h-2 items-end gap-[2px]" title={`Energy ${Math.round(t.energy * 100)}%`}>
          {Array.from({ length: 8 }, (_, i) => (
            <div
              key={i}
              className="w-1 rounded-[1px]"
              style={{
                height: `${40 + i * 8.5}%`,
                background: i < Math.round(t.energy * 8) ? `hsl(${140 - i * 16} 75% 52%)` : '#232833',
              }}
            />
          ))}
        </div>
      </td>
      <td className="px-2">
        <StemStatusCell track={t} job={job} />
      </td>
      <td className="px-2">
        <div className="flex justify-end gap-1">
          {(['a', 'b'] as const).map((d) => (
            <button
              key={d}
              type="button"
              data-deck={d}
              onClick={(e) => {
                e.stopPropagation()
                onLoad(d, t.id)
              }}
              className="h-6 rounded border border-line-2 px-2 text-[10px] font-bold text-muted transition-colors hover:border-deck hover:bg-deck-dim hover:text-deck"
            >
              Load {d.toUpperCase()}
            </button>
          ))}
        </div>
      </td>
    </tr>
  )
}

function DeckDot({ deck }: { deck: DeckId }) {
  return (
    <span data-deck={deck} className="flex size-3.5 shrink-0 items-center justify-center rounded-[3px] bg-deck text-[8px] font-black text-black">
      {deck.toUpperCase()}
    </span>
  )
}
