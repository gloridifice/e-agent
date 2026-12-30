import { Check } from 'lucide-react'
import { themeStyle, type Theme } from '../theme'
import { presets } from './catalog'

export function ThemePicker({ value, change, label = '主题' }: {
  value: Theme; change: (id: 'theme', value: Theme) => void; label?: string
}) {
  return (
    <div className="themes" role="group" aria-label={label}>
      {(Object.keys(presets) as (keyof typeof presets)[]).map(theme => (
        <button key={theme} aria-pressed={value === theme} onClick={() => change('theme', theme)}>
          <span className="mini" style={themeStyle(theme)} aria-hidden>
            <span className="mini-tree"><i /><i /><i /></span>
            <span className="mini-chat"><i /><i /><i /><span /></span>
          </span>
          <span className="theme-name">{presets[theme]}<Check /></span>
        </button>
      ))}
    </div>
  )
}
