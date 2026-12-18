import { useMutation, useQuery } from '@tanstack/react-query'
import { api } from './api'
import { queryClient, queryKeys } from './query'
import type { Job, Track } from './protocol'

export function useTracks() {
  return useQuery({ queryKey: queryKeys.tracks, queryFn: api.tracks, staleTime: 30_000 })
}

export function useTrack(id: string | null | undefined): Track | undefined {
  const { data } = useTracks()
  return id ? data?.find((t) => t.id === id) : undefined
}

export function useJobs() {
  return useQuery({ queryKey: queryKeys.jobs, queryFn: api.jobs, staleTime: 10_000 })
}

/** Most recent job for a track (any status). */
export function useTrackJob(trackId: string | null | undefined): Job | undefined {
  const { data } = useJobs()
  if (!trackId || !data) return undefined
  let best: Job | undefined
  for (const j of data) if (j.track_id === trackId && (!best || j.id > best.id)) best = j
  return best
}

export function useStemBackend() {
  return useQuery({ queryKey: queryKeys.stemBackend, queryFn: api.stemBackend, staleTime: 60_000, retry: 0 })
}

export function useWaveform(track: Pick<Track, 'id' | 'duration' | 'bpm' | 'beat_offset'> | null | undefined) {
  return useQuery({
    queryKey: queryKeys.waveform(track?.id ?? ''),
    queryFn: () => api.waveform(track as Pick<Track, 'id' | 'duration' | 'bpm' | 'beat_offset'>),
    enabled: !!track,
    staleTime: Infinity,
    gcTime: 30 * 60_000,
  })
}

/** The HTTP response can arrive after newer WebSocket updates; never go backwards. */
function upsertJob(job: Job) {
  queryClient.setQueryData<Job[]>(queryKeys.jobs, (old) => {
    const list = old ?? []
    return list.some((j) => j.id === job.id) ? list.map((j) => (j.id === job.id && job.updated_at >= j.updated_at ? job : j)) : [...list, job]
  })
}

export function useSeparateStems() {
  return useMutation({
    mutationFn: (trackId: string) => api.separateStems(trackId),
    onSuccess: (job) => {
      upsertJob(job)
      queryClient.setQueryData<Track[]>(queryKeys.tracks, (old) =>
        old?.map((t) => (t.id === job.track_id && (t.stems === 'none' || t.stems === 'failed') ? { ...t, stems: 'queued' } : t)),
      )
    },
  })
}

export function useUploadTracks() {
  return useMutation({
    mutationFn: (files: File[]) => api.upload(files),
    onSuccess: (added) => {
      queryClient.setQueryData<Track[]>(queryKeys.tracks, (old) => {
        const list = old ?? []
        const ids = new Set(list.map((t) => t.id))
        return [...list, ...added.filter((t) => !ids.has(t.id))]
      })
    },
  })
}

export function useRescan() {
  return useMutation({
    mutationFn: () => api.rescan(),
    onSuccess: (tracks) => queryClient.setQueryData(queryKeys.tracks, tracks),
  })
}
