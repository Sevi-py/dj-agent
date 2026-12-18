import { Fader, type FaderProps } from '@/components/ui/fader'
import { useParamControl } from '@/hooks/use-param-control'
import { PARAM_SPECS } from '@/lib/params'
import type { Param } from '@/lib/protocol'

type Props = Omit<FaderProps, 'value' | 'min' | 'max' | 'defaultValue' | 'onChange' | 'onChangeEnd' | 'rampProgress'> & {
  param: Param
  min?: number
  max?: number
  defaultValue?: number
}

/** A Fader bound to an engine parameter (optimistic local value, throttled set_param). */
export function ParamFader({ param, min, max, defaultValue, ...rest }: Props) {
  const spec = PARAM_SPECS[param.kind]
  const ctl = useParamControl(param)
  const lo = min ?? spec.min
  const hi = max ?? spec.max
  return (
    <Fader
      value={Math.max(lo, Math.min(hi, ctl.value))}
      min={lo}
      max={hi}
      defaultValue={defaultValue ?? spec.default}
      onChange={ctl.set}
      onChangeEnd={ctl.end}
      rampProgress={ctl.rampProgress}
      {...rest}
    />
  )
}
