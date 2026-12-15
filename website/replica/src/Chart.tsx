import { useId, useRef } from 'react'
import { useWidth } from './controls'

function decode(text: string) {
  try {
    const { mark, data, encoding, title } = JSON.parse(text)
    const kind = typeof mark === 'string' ? mark : mark.type
    if (!['line', 'bar', 'area', 'arc'].includes(kind) || !Array.isArray(data.values) || !data.values.length)
      return
    const arc = kind === 'arc',
      x = arc ? encoding.color : encoding.x,
      y = arc ? encoding.theta : encoding.y
    const labels: string[] = [],
      values: number[] = []
    for (const row of data.values) {
      const value = row[y.field],
        label = row[x.field]
      if (
        !Number.isFinite(value) ||
        label == null ||
        labels.includes(String(label)) ||
        ((arc || kind === 'area') && value < 0)
      )
        return
      labels.push(String(label))
      values.push(value)
    }
    if (arc && !values.some((v) => v > 0)) return
    return { kind, labels, values, title: String(title ?? ''), unit: String(y.title ?? '') }
  } catch {
    return
  }
}
const palette = ['var(--accent)', 'var(--success)', 'var(--error)', 'var(--warning)', 'var(--link_hover)']
export default function Chart({ text }: { text: string }) {
  const ref = useRef<HTMLDivElement>(null),
    w = Math.max(220, useWidth(ref)),
    id = useId()
  const chart = decode(text)
  if (!chart) return <pre>{text}</pre>
  const { kind, labels, values, title, unit } = chart
  const total = values.reduce((a, b) => a + b, 0),
    n = values.length
  const high = Math.max(0, ...values),
    low = Math.min(0, ...values),
    range = high - low || 1
  const h = Math.min(230, Math.max(150, w * 0.29)),
    span = w - 44,
    bar = kind === 'bar'
  const x = (i: number) => 32 + span * (bar || n === 1 ? (i + 0.5) / n : i / (n - 1))
  const y = (v: number) => 10 + h * (1 - (v - low) / range)
  const points = values.map((v, i) => `${x(i)},${y(v)}`).join(' ')
  const stride = Math.max(1, Math.ceil((n * 64) / span))
  return (
    <div
      ref={ref}
      className="chart"
      role="img"
      aria-label={`${title}: ${labels.map((l, i) => l + ' ' + values[i]).join(', ')}`}
    >
      <div>{title}</div>
      {unit && <div>{unit}</div>}
      {kind === 'arc' ? (
        <div className="pie">
          <svg viewBox="0 0 100 100">
            {values.map((v, i) => (
              <circle
                key={i}
                cx="50"
                cy="50"
                r="24"
                fill="none"
                pathLength="100"
                strokeWidth="48"
                stroke={palette[i % palette.length]}
                strokeDasharray={`${(100 * v) / total} 100`}
                strokeDashoffset={(-100 * values.slice(0, i).reduce((a, b) => a + b, 0)) / total}
                transform="rotate(-90 50 50)"
              >
                <title>
                  {labels[i]}: {v}
                </title>
              </circle>
            ))}
          </svg>
          <div>
            {labels.map((l, i) => (
              <p key={l}>
                <i style={{ background: palette[i % palette.length] }} />
                {l}　{values[i]} · {Math.round((values[i] / total) * 100)}%
              </p>
            ))}
          </div>
        </div>
      ) : (
        <svg width="100%" height={h + 34} viewBox={`0 0 ${w} ${h + 34}`}>
          <defs>
            <linearGradient id={id} x2="0" y2="1">
              <stop stopColor="var(--accent)" stopOpacity=".18" />
              <stop offset="1" stopColor="var(--accent)" stopOpacity=".025" />
            </linearGradient>
          </defs>
          {[0, 1, 2, 3, 4].map((i) => {
            const v = low + (range * i) / 4
            return (
              <g key={i}>
                <line
                  x1="32"
                  x2={w - 12}
                  y1={y(v)}
                  y2={y(v)}
                  stroke="var(--border)"
                  strokeDasharray={i ? '4 2' : undefined}
                />
                <text x="27" y={y(v) + 4} textAnchor="end">
                  {+v.toFixed(2)}
                </text>
              </g>
            )
          })}
          {!bar && (
            <>
              <polygon points={`${x(0)},${y(0)} ${points} ${x(n - 1)},${y(0)}`} fill={`url(#${id})`} />
              <polyline points={points} stroke="var(--accent)" strokeWidth="2.5" fill="none" />
            </>
          )}
          {labels.map((l, i) => (
            <g key={l}>
              {bar ? (
                <rect
                  x={x(i) - (span / n) * 0.32}
                  width={(span / n) * 0.64}
                  y={Math.min(y(0), y(values[i]))}
                  height={Math.abs(y(0) - y(values[i]))}
                  fill="var(--accent)"
                  rx="3"
                />
              ) : (
                <circle cx={x(i)} cy={y(values[i])} r="5" fill="var(--accent)" />
              )}
              <title>
                {l}: {values[i]}
              </title>
              {i % stride === 0 && (
                <text
                  x={x(i)}
                  y={h + 26}
                  textAnchor={bar || n === 1 ? 'middle' : i === 0 ? 'start' : i === n - 1 ? 'end' : 'middle'}
                >
                  {l}
                </text>
              )}
            </g>
          ))}
        </svg>
      )}
    </div>
  )
}
