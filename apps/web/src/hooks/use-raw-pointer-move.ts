import { useEffect, type RefObject } from 'react'

/**
 * Pointer movement at the device's full report rate (up to 1000 Hz with gaming mice)
 * via `pointerrawupdate`, falling back to `pointermove` (once per frame) elsewhere.
 * The handler must read state from refs: it is attached once.
 */
export function useRawPointerMove(ref: RefObject<HTMLElement | null>, handler: RefObject<(e: PointerEvent) => void>) {
  useEffect(() => {
    const el = ref.current
    if (!el) return
    const raw = 'onpointerrawupdate' in window
    const type = (raw ? 'pointerrawupdate' : 'pointermove') as 'pointermove'
    const onMove = (e: PointerEvent) => handler.current(e)
    el.addEventListener(type, onMove)
    return () => el.removeEventListener(type, onMove)
  }, [ref, handler])
}
