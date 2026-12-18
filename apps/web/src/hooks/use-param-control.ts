import { useCallback, useEffect, useRef, useState } from 'react'
import { paramKey, sendThrottled } from '@/lib/commands'
import { findRamp, getParamValue, PARAM_SPECS } from '@/lib/params'
import type { Param } from '@/lib/protocol'
import { useEngine } from '@/lib/store'

export interface ParamControl {
  value: number
  serverValue: number
  rampProgress: number | null
  set: (v: number) => void
  end: () => void
}

/**
 * Optimistic binding of a control to an engine `Param`: while the user drags we show the
 * local value (repainted once per frame) and stream `set_param` commands at up to 250 Hz,
 * so the engine receives the pointer's full resolution; shortly after release we hand
 * back to the server value (so ramps / the agent moving the control are reflected).
 */
export function useParamControl(param: Param, interval = 4): ParamControl {
  const kind = param.kind
  const deck = 'deck' in param ? param.deck : null
  const serverValue = useEngine((s) => (s.state ? getParamValue(s.state, param) : PARAM_SPECS[kind].default))
  const rampProgress = useEngine((s) => findRamp(s.state, param)?.progress ?? null)
  const [local, setLocal] = useState<number | null>(null)
  const releaseTimer = useRef<number | null>(null)
  const localFrame = useRef<number | null>(null)
  const pendingLocal = useRef<number | null>(null)
  const paramRef = useRef(param)
  useEffect(() => {
    paramRef.current = param
  })
  useEffect(() => () => {
    if (releaseTimer.current !== null) window.clearTimeout(releaseTimer.current)
    if (localFrame.current !== null) cancelAnimationFrame(localFrame.current)
  }, [])

  const set = useCallback(
    (v: number) => {
      if (releaseTimer.current !== null) {
        window.clearTimeout(releaseTimer.current)
        releaseTimer.current = null
      }
      pendingLocal.current = v
      localFrame.current ??= requestAnimationFrame(() => {
        localFrame.current = null
        setLocal(pendingLocal.current)
      })
      const p = paramRef.current
      sendThrottled(`set:${paramKey(p)}`, { type: 'set_param', param: p, value: v }, interval)
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [kind, deck, interval],
  )

  const end = useCallback(() => {
    if (releaseTimer.current !== null) window.clearTimeout(releaseTimer.current)
    releaseTimer.current = window.setTimeout(() => {
      releaseTimer.current = null
      setLocal(null)
    }, 400)
  }, [])

  return { value: local ?? serverValue, serverValue, rampProgress, set, end }
}
