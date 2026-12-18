import { QueryClient } from '@tanstack/react-query'

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      retry: 1,
      refetchOnWindowFocus: false,
    },
  },
})

export const queryKeys = {
  tracks: ['tracks'] as const,
  jobs: ['jobs'] as const,
  stemBackend: ['stem-backend'] as const,
  waveform: (id: string) => ['waveform', id] as const,
}
