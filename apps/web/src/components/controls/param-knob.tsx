import { Knob, type KnobProps } from '@/components/ui/knob'
import { useParamControl } from '@/hooks/use-param-control'
import { PARAM_SPECS } from '@/lib/params'
import type { Param } from '@/lib/protocol'

type Props = Omit<KnobProps, 'value' | 'min' | 'max' | 'defaultValue' | 'onChange' | 'onChangeEnd' | 'rampProgress'> & {
  param: Param
  min?: number
  max?: number
  defaultValue?: number
}

/** A Knob bound to an engine parameter (optimistic local value, throttled set_param). */
export function ParamKnob({ param, min, max, defaultValue, ...rest }: Props) {
  const spec = PARAM_SPECS[param.kind]
  const ctl = useParamControl(param)
  return (
    <Knob
      value={ctl.value}
      min={min ?? spec.min}
      max={max ?? spec.max}
      defaultValue={defaultValue ?? spec.default}
      onChange={ctl.set}
      onChangeEnd={ctl.end}
      rampProgress={ctl.rampProgress}
      {...rest}
    />
  )
}
