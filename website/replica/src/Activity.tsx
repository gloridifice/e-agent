import { useRef, useState } from 'react'
import { LoaderCircle, type LucideIcon } from 'lucide-react'
import { activity, protectedDetail, type Item, type Activity } from './simulation'
import { Clock, CopyButton, duration, useText, useWidth } from './controls'

export interface Call {
  index: number
  value: Activity
}
const isFile = (a: Activity) => /^(read|edit|读取|编辑)\s/i.test(a.label)
function sameRow(a: Activity, b: Activity) {
  if (a.image || b.image) return !!a.image && !!b.image
  return isFile(a) && isFile(b)
}

export function groups(items: Item[]) {
  const result: ({ index: number; message: Item } | { index: number; rows: Call[][]; closed: boolean })[] = []
  for (let i = 0; i < items.length;) {
    if (!activity(items[i])) {
      result.push({ index: i, message: items[i] })
      i++
      continue
    }
    const index = i,
      rows: Call[][] = []
    for (; i < items.length; i++) {
      const value = activity(items[i])
      if (!value) break
      const last = rows.at(-1)
      if (last && sameRow(last[0].value, value)) last.push({ index: i, value })
      else rows.push([{ index: i, value }])
    }
    result.push({ index, rows, closed: i < items.length && 'Answer' in items[i] })
  }
  return result
}
export function Label({ value }: { value: Activity }) {
  const t = useText()
  const [verb, ...parts] = value.label.split(' ')
  const detail = parts.join(' ').replace(protectedDetail, t('protectedDetail'))
  return (
    <>
      <b>{value.thinking ? t('thinking') : verb}</b>{' '}
      {value.thinking ? value.detail.replace(/\s+/g, ' ') : isFile(value) ? detail.split(/[\\/]/).at(-1) : detail}
    </>
  )
}
export function ActivityGallery({ calls, zoom }: { calls: Call[]; zoom: (src: string) => void }) {
  const photos = calls.filter(c => c.value.image)
  return photos.length ? <Gallery photos={photos} zoom={zoom} /> : null
}

function Gallery({ photos, zoom }: { photos: Call[]; zoom: (src: string) => void }) {
  const ref = useRef<HTMLDivElement>(null)
  const width = useWidth(ref)
  const [ratios, setRatios] = useState<Record<string, number>>({})
  const count = Math.min(photos.length, Math.max(1, Math.round((width + 6) / 226)))
  const col = Math.min(480, (width + 6) / count - 6)
  const heights = Array<number>(count).fill(0)
  const tiles = photos.map(({ index, value: { image, detail } }) => {
    const ratio = ratios[image!] ?? 1
    const top = Math.min(...heights),
      slot = heights.indexOf(top),
      w = Math.min(col, 600 / ratio),
      height = w * ratio
    heights[slot] += height + 6
    return (
      <div key={index} style={{ left: slot * (col + 6), top, width: w, height }}>
        <button onClick={() => zoom(image!)}>
          <img
            src={image}
            alt={detail}
            onLoad={(e) => {
              const img = e.currentTarget
              setRatios((old) => ({ ...old, [image!]: img.naturalHeight / img.naturalWidth }))
            }}
          />
        </button>
        <CopyButton image={image} />
      </div>
    )
  })
  return (
    <div ref={ref} className="gallery" style={{ height: Math.max(...heights) }}>
      {tiles}
    </div>
  )
}
export function CallRow({ row, selected, pick, marker = true, icon: Icon }: {
  row: Call[]
  selected: number
  pick: (index: number, expand: boolean) => void
  marker?: boolean
  icon?: LucideIcon
}) {
  const t = useText()
  const running = row.some(c => c.value.timing === 'Running')
  const timing = row[0].value.timing
  return (
    <div className={'calls' + (row.length === 1 ? ' single' : '')}>
      {row.map(({ value, index }, n) => (
        <button
          key={index}
          title={value.label.replace(protectedDetail, t('protectedDetail')) || value.detail}
          className={index === selected ? 'selected' : ''}
          data-position={value.trace?.position}
          data-failed={value.trace?.failed || undefined}
          data-running={value.timing === 'Running' || undefined}
          onClick={(e) => pick(index, e.detail === 2)}
        >
          {marker && n === 0 && (running ? <LoaderCircle className="spin" size={12} /> : Icon ? <Icon /> : <i>•</i>)}
          <span>
            <Label value={value} />
            {n < row.length - 1 ? ';' : ''}
          </span>
          {!marker && value.timing === 'Running' && (
            value.startedAt === undefined ? <time>{t('running')}</time> :
              <Clock key={value.startedAt} start={value.startedAt} label={t('running')} />
          )}
          {row.length === 1 && !isFile(value) && timing && timing !== 'Running' && (
            <time>{marker ? (timing.Finished / 1000).toFixed(1) + 's' : duration(timing.Finished)}</time>
          )}
        </button>
      ))}
    </div>
  )
}

export function Activities({
  rows,
  closed,
  selected,
  pick,
  zoom,
  iconFor,
}: {
  rows: Call[][]
  closed: boolean
  selected: number
  pick: (index: number, expand: boolean) => void
  zoom: (url: string) => void
  iconFor?: (call: Call) => LucideIcon
}) {
  const t = useText()
  const [expanded, setExpanded] = useState(false)
  const fold = closed && rows.length > 6,
    count = rows.length - 6
  return (
    <div className="activities">
      {rows.map((row, i) => {
        if (fold && !expanded && i > 3 && i < rows.length - 3) return null
        const appear = !fold || expanded || i !== 3
        return (
          <div key={row[0].index}>
            {fold && i === 3 && (
              <button className="fold" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
                … {expanded ? t('collapse') : t('showRows').replace('{n}', String(count))}
              </button>
            )}
            {appear && (
              <CallRow row={row} selected={selected} pick={pick} icon={iconFor?.(row[0])} />
            )}
            {appear && <ActivityGallery calls={row} zoom={zoom} />}
          </div>
        )
      })}
    </div>
  )
}
