export const TRACK_MIME = 'application/x-dj-track'

export function hasTrack(dt: DataTransfer | null): boolean {
  return !!dt && Array.from(dt.types).includes(TRACK_MIME)
}

export function hasFiles(dt: DataTransfer | null): boolean {
  return !!dt && Array.from(dt.types).includes('Files')
}
