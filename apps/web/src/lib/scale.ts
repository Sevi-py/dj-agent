import { clamp } from './utils'

export interface Scale {
  toNorm: (v: number) => number
  fromNorm: (n: number) => number
}

/** Linear scale, or piecewise-linear with `center` mapped to 0.5 (EQ, trim, filter). */
export function makeScale(min: number, max: number, center?: number): Scale {
  if (center === undefined || center <= min || center >= max) {
    return {
      toNorm: (v) => clamp((v - min) / (max - min), 0, 1),
      fromNorm: (n) => min + clamp(n, 0, 1) * (max - min),
    }
  }
  return {
    toNorm: (v) =>
      v <= center ? clamp(((v - min) / (center - min)) * 0.5, 0, 0.5) : clamp(0.5 + ((v - center) / (max - center)) * 0.5, 0.5, 1),
    fromNorm: (n) => {
      const c = clamp(n, 0, 1)
      return c <= 0.5 ? min + (c / 0.5) * (center - min) : center + ((c - 0.5) / 0.5) * (max - center)
    },
  }
}
