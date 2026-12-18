// One shared requestAnimationFrame loop for every per-frame visual.

import { useEffect, useRef } from 'react'
import { updateLive } from './live'

type FrameFn = (now: number) => void

const subscribers = new Set<FrameFn>()
let raf: number | null = null

function tick(now: number): void {
  updateLive(now)
  for (const fn of subscribers) fn(now)
  raf = subscribers.size > 0 ? requestAnimationFrame(tick) : null
}

export function subscribeFrame(fn: FrameFn): () => void {
  subscribers.add(fn)
  if (raf === null) raf = requestAnimationFrame(tick)
  return () => {
    subscribers.delete(fn)
  }
}

/** Run `fn` every animation frame while mounted. `fn` may change between renders. */
export function useFrame(fn: FrameFn): void {
  const ref = useRef(fn)
  useEffect(() => {
    ref.current = fn
  })
  useEffect(() => subscribeFrame((now) => ref.current(now)), [])
}
