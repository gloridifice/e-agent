import type { CSSProperties } from 'react'
import * as themes from 'desktop:themes'

export type Theme = keyof typeof themes

export function themeStyle(preset: Theme) {
  const { colors, radius } = themes[preset]
  return Object.fromEntries([
    ...Object.entries(colors).map(([k, v]) => [`--${k}`, v]),
    ...Object.entries(radius).map(([k, v]) => [`--${k}`, `${v}px`]),
  ]) as CSSProperties
}
